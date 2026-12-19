//! 会话帧编解码：`[u32 header_len LE][JSON header][u32 payload_len LE][payload]`。
//!
//! 与 iroh 无耦合：Reader/Writer 泛型于 `AsyncRead`/`AsyncWrite`，测试用
//! `tokio::io::duplex`，生产端接 iroh 的 `RecvStream`/`SendStream`。

use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};

use crate::lan_sync::protocol::{LanMessage, LAN_MAX_PAYLOAD};

/// 预认证（陌生连接）首帧的 header 上限：首帧只可能是 PairRequest / Ping 这类
/// 小型控制帧。会话期的大 payload 帧必须在信任/准入之后才允许——否则任何人
/// 都能让本端在通过准入前就分配数 MB 缓冲（见 frame.rs 的读取函数）。
pub(crate) const PREAUTH_MAX_HEADER: usize = 16 * 1024;

pub(crate) struct FrameReader<R> {
    read: R,
}

pub(crate) struct FrameWriter<W> {
    write: W,
}

impl<R: AsyncRead + Unpin> FrameReader<R> {
    pub(crate) fn new(read: R) -> Self {
        Self { read }
    }

    pub(crate) async fn read_message(&mut self) -> Result<(LanMessage, Option<Vec<u8>>), String> {
        let header_len = self.read_u32().await? as usize;
        if header_len > LAN_MAX_PAYLOAD {
            return Err("帧头超限".to_string());
        }
        let mut header = vec![0u8; header_len];
        self.read
            .read_exact(&mut header)
            .await
            .map_err(|e| e.to_string())?;
        let msg: LanMessage = serde_json::from_slice(&header).map_err(|e| e.to_string())?;

        if !carries_payload(&msg) {
            return Ok((msg, None));
        }
        let payload_len = self.read_u32().await? as usize;
        if payload_len > LAN_MAX_PAYLOAD {
            return Err("payload 超限".to_string());
        }
        let mut payload = vec![0u8; payload_len];
        self.read
            .read_exact(&mut payload)
            .await
            .map_err(|e| e.to_string())?;
        Ok((msg, Some(payload)))
    }

    async fn read_u32(&mut self) -> Result<u32, String> {
        let mut buf = [0u8; 4];
        self.read
            .read_exact(&mut buf)
            .await
            .map_err(|e| e.to_string())?;
        Ok(u32::from_le_bytes(buf))
    }
}

impl<W: AsyncWrite + Unpin> FrameWriter<W> {
    pub(crate) fn new(write: W) -> Self {
        Self { write }
    }

    pub(crate) async fn write_message(
        &mut self,
        msg: &LanMessage,
        payload: Option<&[u8]>,
    ) -> Result<(), String> {
        // 发送侧上限（v0.9.2 A4）：与 reader 的 LAN_MAX_PAYLOAD 对齐。此前只有
        // 接收侧拒收——>8MB 的手动发送会完整写出、再被对端 reader 判超限并拆掉
        // 整条会话。这里是所有发送方（手动/整组/auto）的唯一咽喉，超限在写出前拒绝。
        if payload.map_or(0, |p| p.len()) > LAN_MAX_PAYLOAD {
            return Err("payload 超限".to_string());
        }
        let header = serde_json::to_vec(msg).map_err(|e| e.to_string())?;
        if header.len() > LAN_MAX_PAYLOAD {
            return Err("帧头过大".to_string());
        }
        self.write
            .write_all(&(header.len() as u32).to_le_bytes())
            .await
            .map_err(|e| e.to_string())?;
        self.write
            .write_all(&header)
            .await
            .map_err(|e| e.to_string())?;
        if let Some(data) = payload {
            self.write
                .write_all(&(data.len() as u32).to_le_bytes())
                .await
                .map_err(|e| e.to_string())?;
            self.write
                .write_all(data)
                .await
                .map_err(|e| e.to_string())?;
        }
        self.write.flush().await.map_err(|e| e.to_string())
    }
}

/// 该帧后面是否还会跟一段 payload 段（`[u32 len][bytes]`）。
pub(crate) fn carries_payload(msg: &LanMessage) -> bool {
    matches!(
        msg,
        LanMessage::ClipPush { empty: false, .. } | LanMessage::ClipResponse { empty: false, .. }
    )
}

/// 预认证首帧读取（陌生连接准入前）：header 上限收紧到 `PREAUTH_MAX_HEADER`，
/// 且拒绝任何携带 payload 的帧。
///
/// 动机（内存放大防护）：`handle_inbound` 对任何能完成 QUIC 握手的连接都会读
/// 首帧，而 `LAN_MAX_PAYLOAD` 是 8MB——攻击者用 N 条连接各声明一个 8MB payload，
/// 就能在通过信任/准入校验之前把内存放大到 N×16MB（payload + 回放字节各一份）。
/// 首帧合法形态只有 PairRequest / Ping，均为小型控制帧；携带 payload 的帧在此
/// 直接拒绝（不读取 payload，连接随后被关闭）。
pub(crate) async fn read_preauth_message_with_raw<R: AsyncRead + Unpin>(
    read: &mut R,
) -> Result<(LanMessage, Vec<u8>), String> {
    let mut len_buf = [0u8; 4];
    read.read_exact(&mut len_buf)
        .await
        .map_err(|e| e.to_string())?;
    let header_len = u32::from_le_bytes(len_buf) as usize;
    if header_len == 0 || header_len > PREAUTH_MAX_HEADER {
        return Err("预认证帧头超限".to_string());
    }
    let mut raw = Vec::with_capacity(4 + header_len);
    raw.extend_from_slice(&len_buf);
    let mut header = vec![0u8; header_len];
    read.read_exact(&mut header)
        .await
        .map_err(|e| e.to_string())?;
    raw.extend_from_slice(&header);
    let msg: LanMessage = serde_json::from_slice(&header).map_err(|e| e.to_string())?;
    if carries_payload(&msg) {
        return Err("预认证帧不得携带 payload".to_string());
    }
    Ok((msg, raw))
}

/// 会话读回放适配器（v0.9.2 A2）：先把 `prefix`（已被入站首帧路由消费的线格式
/// 字节）排空，再透传内部流。会话循环由此无损地看到「首帧 + 流的剩余部分」——
/// 首帧既不丢失（否则拨号方的首发 Ping 被吞、对端会话凭空少一帧），也不重复
/// （prefix 未排空前绝不 poll 内部流，前缀与后续字节不会交错）。
pub(super) struct PrefixedFrame<R> {
    prefix: Vec<u8>,
    pos: usize,
    inner: R,
}

impl<R> PrefixedFrame<R> {
    pub(super) fn new(prefix: Vec<u8>, inner: R) -> Self {
        Self {
            prefix,
            pos: 0,
            inner,
        }
    }
}

impl<R: AsyncRead + Unpin> AsyncRead for PrefixedFrame<R> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let this = self.get_mut();
        if this.pos < this.prefix.len() {
            // 只回前缀字节，立即 Ready（read_exact 的 buf 必有剩余容量）
            let n = (this.prefix.len() - this.pos).min(buf.remaining());
            buf.put_slice(&this.prefix[this.pos..this.pos + n]);
            this.pos += n;
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut this.inner).poll_read(cx, buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    /// 发送侧超限（v0.9.2 A4）：>LAN_MAX_PAYLOAD 的 payload 在写出前被拒，
    /// 对端读半甚至收不到任何字节（而不是收到半帧后被 reader 拆会话）。
    #[tokio::test]
    async fn writer_rejects_oversized_payload_before_writing() {
        let (a, mut b) = duplex(64 * 1024);
        let mut writer = FrameWriter::new(a);
        let msg = LanMessage::ClipPush {
            clip_type: "text".into(),
            empty: false,
            category_name: None,
            category_color: None,
            display_name: None,
            auto: false,
            origin_node_id: None,
        };
        let oversized = vec![0u8; LAN_MAX_PAYLOAD + 1];
        let err = writer
            .write_message(&msg, Some(&oversized))
            .await
            .expect_err("超限 payload 必须在写出前被拒绝");
        assert_eq!(err, "payload 超限");
        // 拒绝发生在首字节写出之前：对端只观察到干净的 EOF
        drop(writer);
        let mut sink = Vec::new();
        use tokio::io::AsyncReadExt as _;
        let n = b.read_to_end(&mut sink).await.unwrap();
        assert_eq!(n, 0, "超限拒绝不得写出任何字节，实际：{sink:?}");
    }

    #[tokio::test]
    async fn frame_roundtrips_with_payload() {
        let (a, b) = duplex(64 * 1024);
        let mut writer = FrameWriter::new(a);
        let mut reader = FrameReader::new(b);
        let msg = LanMessage::ClipPush {
            clip_type: "text".into(),
            empty: false,
            category_name: Some("工作".into()),
            category_color: None,
            display_name: None,
            auto: false,
            origin_node_id: None,
        };
        writer.write_message(&msg, Some(b"hello")).await.unwrap();
        let (back, payload) = reader.read_message().await.unwrap();
        assert_eq!(back, msg);
        assert_eq!(payload.as_deref(), Some(&b"hello"[..]));
    }

    #[tokio::test]
    async fn empty_push_has_no_payload() {
        let (a, b) = duplex(4096);
        let mut writer = FrameWriter::new(a);
        let mut reader = FrameReader::new(b);
        writer.write_message(&LanMessage::Ping, None).await.unwrap();
        let (msg, payload) = reader.read_message().await.unwrap();
        assert_eq!(msg, LanMessage::Ping);
        assert_eq!(payload, None);
    }

    #[tokio::test]
    async fn oversize_payload_length_is_rejected() {
        // 手工构造「header empty=false + 恶意 payload_len 超限」的帧，走裸 duplex 喂给 reader
        let header = br#"{"kind":"clipPush","clip_type":"text","empty":false}"#;
        let mut raw = Vec::new();
        raw.extend_from_slice(&(header.len() as u32).to_le_bytes());
        raw.extend_from_slice(header);
        raw.extend_from_slice(&((LAN_MAX_PAYLOAD as u32) + 1).to_le_bytes());
        let (mut a, b) = duplex(64 * 1024);
        tokio::spawn(async move {
            use tokio::io::AsyncWriteExt as _;
            a.write_all(&raw).await.unwrap();
        });
        let mut reader = FrameReader::new(b);
        assert!(reader.read_message().await.is_err());
    }

    /// 预认证首帧只可能是小型控制帧：超限 header 在分配前拒绝。
    #[tokio::test]
    async fn preauth_reader_rejects_oversized_header() {
        let (mut a, b) = duplex(64 * 1024);
        let len = (PREAUTH_MAX_HEADER as u32) + 1;
        a.write_all(&len.to_le_bytes()).await.unwrap();
        let mut reader = b;
        let error = read_preauth_message_with_raw(&mut reader)
            .await
            .unwrap_err();
        assert!(error.contains("帧头超限"), "got: {error}");
    }

    /// 预认证阶段不得接受任何携带 payload 的帧（ClipPush/ClipResponse 非空）：
    /// reader 必须在读到 payload_len 之前就拒绝，且不会尝试读取 payload——
    /// 对端不继续发送时函数也应立即返回而不是挂起等数据。
    #[tokio::test]
    async fn preauth_reader_rejects_payload_frames_without_waiting_for_payload() {
        let header = br#"{"kind":"clipPush","clip_type":"text","empty":false}"#;
        let (mut a, b) = duplex(64 * 1024);
        a.write_all(&(header.len() as u32).to_le_bytes())
            .await
            .unwrap();
        a.write_all(header).await.unwrap();
        // 只写 payload_len，不写 payload：reader 若尝试读取 payload 会挂起
        a.write_all(&(LAN_MAX_PAYLOAD as u32).to_le_bytes())
            .await
            .unwrap();
        let mut reader = b;
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            read_preauth_message_with_raw(&mut reader),
        )
        .await
        .expect("预认证 reader 不得等待 payload")
        .unwrap_err();
        assert!(result.contains("预认证"), "got: {result}");
    }

    /// 正常路径：Ping 首帧可读，回放字节与线格式完全一致（会话循环据此重放首帧）。
    #[tokio::test]
    async fn preauth_reader_accepts_ping_and_replays_raw_bytes() {
        let (mut a, b) = duplex(4096);
        let mut writer = FrameWriter::new(&mut a);
        writer.write_message(&LanMessage::Ping, None).await.unwrap();
        let header = br#"{"kind":"ping"}"#;
        let mut expected = Vec::new();
        expected.extend_from_slice(&(header.len() as u32).to_le_bytes());
        expected.extend_from_slice(header);

        let mut reader = b;
        let (msg, raw) = read_preauth_message_with_raw(&mut reader).await.unwrap();
        assert_eq!(msg, LanMessage::Ping);
        assert_eq!(raw, expected);
    }
}
