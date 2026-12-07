//! v6 明文会话层：泛型于 `AsyncRead`/`AsyncWrite` 的双工帧循环。
//!
//! 传输安全由 iroh QUIC TLS 承担（线格式即明文 JSON header + payload，见
//! frame.rs）；本文件只负责「读任务 + 控制主循环」的会话编排与入站帧处理。
//! 接收内容的落库决策（文本/链接/颜色/HTML/图片/文件的落库、落盘与写剪贴板
//! 编排）在子模块 `session/apply.rs`。

use std::sync::{Arc, Mutex};

use base64::Engine as _;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;

use crate::clipboard::read_current_clipboard;
use crate::events::{
    DeviceCategoryReceived, DeviceClipReceiveFailed, EVENT_DEVICE_CATEGORY_RECEIVED,
    EVENT_DEVICE_CLIP_RECEIVE_FAILED,
};
use crate::lan_sync::autopush::RecentReceived;
use crate::lan_sync::frame::{FrameReader, FrameWriter};
use crate::lan_sync::protocol::LanMessage;
use crate::lan_sync::{ControlMsg, LanEventSink};
use crate::models::{AppendCopyState, ClipboardRead};
use crate::store::Store;

mod apply;
mod dispatch;
#[cfg(test)]
mod tests;

use self::dispatch::{handle_frame, BatchState};

type OutboundFrame = (LanMessage, Option<Vec<u8>>);

/// Report frames written even if the session is cancelled partway through a job.
struct CategoryProgress {
    written: Vec<bool>,
    result: Option<tokio::sync::oneshot::Sender<Vec<bool>>>,
}

impl Drop for CategoryProgress {
    fn drop(&mut self) {
        if let Some(result) = self.result.take() {
            let _ = result.send(std::mem::take(&mut self.written));
        }
    }
}

/// 会话心跳间隔：到点发一帧 Ping 保活（中继/NAT 路径的中间设备会掐空闲流）。
const HEARTBEAT_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);

/// 单个会话的固定上下文：事件出口、落库句柄与对端标识。
/// DeviceLinkRegistry 在建立双向流后构造它并调用 `run_session_loop`。
/// Clone 全部是 Arc/Store(PathBuf)/String 句柄的浅拷贝：单条接收的落库/
/// 落盘/剪贴板写要移进 spawn_blocking，克隆整个 ctx 即可带走全部依赖。
#[derive(Clone)]
pub(crate) struct SessionCtx {
    pub sink: Arc<dyn LanEventSink>,
    pub store: Store,
    /// 对端 EndpointId 的 hex（64 字符）：v5 事件的设备标识。
    pub peer_node_id: String,
    pub peer_device_name: String,
    /// 本机 EndpointId 的 hex（64 字符）：接收侧 origin 自环防御的比对基准
    ///（spec §3 第三道）。
    pub local_node_id: String,
    /// 最近接收哈希滑窗（共享 registry 级单例）：auto 路径登记，发送侧
    /// 扇出经同一实例防回推。
    pub recent: Arc<RecentReceived>,
    pub endpoint: Option<iroh::Endpoint>,
    /// 追加复制会话状态（与 clipboard watcher 共享同一实例）：活跃期间
    /// auto 接收跳过剪贴板写（见 append_session_active）。
    pub append_copy_state: Arc<Mutex<AppendCopyState>>,
}

/// 会话内统一事件出口：payload 序列化失败按 Null 发出（与 v4 行为一致）。
fn emit<E: serde::Serialize>(ctx: &SessionCtx, event: &str, payload: E) {
    let value = serde_json::to_value(payload).unwrap_or(serde_json::Value::Null);
    ctx.sink.emit(event, &value);
}

/// EndpointId 前 4 字节 hex —— UI 指纹短码（非安全锚点，仅展示核对用）。
/// registry 的配对流程消费；纯函数独立测试。
pub(crate) fn fingerprint_hex(endpoint_id: &[u8; 32]) -> String {
    endpoint_id
        .iter()
        .take(4)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// 接收侧解析/落库失败：emit 诊断事件 + 打印日志，避免静默丢弃。
fn emit_clip_receive_failed(ctx: &SessionCtx, reason: String) {
    eprintln!("[lan-sync] 接收条目失败：{reason}");
    emit(
        ctx,
        EVENT_DEVICE_CLIP_RECEIVE_FAILED,
        &DeviceClipReceiveFailed {
            node_id: ctx.peer_node_id.clone(),
            reason,
        },
    );
}

/// 整组接收完成：emit 汇总事件（接收端据此刷新一次列表并提示）。
fn emit_category_received(ctx: &SessionCtx, category_name: String, count: u32, failed: u32) {
    emit(
        ctx,
        EVENT_DEVICE_CATEGORY_RECEIVED,
        &DeviceCategoryReceived {
            node_id: ctx.peer_node_id.clone(),
            category_name,
            count,
            failed,
        },
    );
}

/// 读取当前剪贴板并转换为 LAN 协议要发的 `(clip_type, payload_bytes)`。
fn read_current_payload() -> Result<Option<(String, Vec<u8>)>, String> {
    match read_current_clipboard()? {
        ClipboardRead::Item(item) => {
            let clip_type = item.clip_type.clone();
            let text = if clip_type == "image" {
                // 图片存的是 png bytes，需要编码成 data url 以复用 captured_item_from_payload
                image_data_url(&item.image_bytes)?
            } else {
                item.text.clone()
            };
            Ok(Some((clip_type, text.into_bytes())))
        }
        _ => Ok(None),
    }
}

fn image_data_url(bytes: &Option<Vec<u8>>) -> Result<String, String> {
    let png = bytes.as_ref().ok_or_else(|| "无图片数据".to_string())?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(png);
    Ok(format!("data:image/png;base64,{}", b64))
}

/// 接收路径的分组字段上限：与本地 `clean_display_name` 的 80 字符口径对齐，
/// 防已配对对端灌超长字符串污染本地 DB 与 UI 事件流。
pub(crate) const MAX_CATEGORY_NAME_LEN: usize = 80;
pub(crate) const MAX_CATEGORY_COLOR_LEN: usize = 32;
/// The reader drains incoming frames independently of the single writer. A whole
/// category is one writer job, so neither another push nor a reply can split it.
pub(crate) async fn run_session_loop<R, W>(
    read: R,
    write: W,
    ctx: SessionCtx,
    mut control_rx: mpsc::Receiver<ControlMsg>,
    mut dead: tokio::sync::oneshot::Receiver<()>,
) where
    R: AsyncRead + Unpin + Send + 'static,
    W: AsyncWrite + Unpin + Send + 'static,
{
    use iroh::Watcher as _;

    let peer_label = ctx.peer_device_name.clone();
    eprintln!("[lan-sync] 会话开始：{peer_label}");
    let mut addresses = ctx.endpoint.as_ref().map(iroh::Endpoint::watch_addr);
    let initial = addresses.as_mut().map(|watch| watch.get());
    let mut reader = FrameReader::new(read);
    let mut writer = FrameWriter::new(write);
    let (replies, mut reply_rx) = mpsc::channel(4);
    // JoinSet aborts the reader even when the registry cancels the whole session task.
    let mut reader_task = tokio::task::JoinSet::new();
    reader_task.spawn(async move {
        let mut batch: Option<BatchState> = None;
        while let Ok(frame) = reader.read_message().await {
            if !handle_frame(frame, &ctx, &replies, &mut batch).await {
                break;
            }
        }
    });

    let write_loop = async {
        if let Some(addr) = initial {
            writer.write_message(&address_message(addr), None).await?;
        }
        let mut heartbeat = tokio::time::interval_at(
            tokio::time::Instant::now() + HEARTBEAT_INTERVAL,
            HEARTBEAT_INTERVAL,
        );
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                control = control_rx.recv() => match control {
                    Some(ControlMsg::SendCategory { category_name, category_color, items, written }) => {
                        let mut progress = CategoryProgress {
                            written: vec![false; items.len()],
                            result: Some(written),
                        };
                        send_category(&mut writer, category_name, category_color, &items, &mut progress.written).await?;
                    }
                    Some(ControlMsg::SendClip { clip_type, payload, category_name, category_color, display_name, auto, origin_node_id }) => {
                        let msg = LanMessage::ClipPush {
                            clip_type, empty: payload.is_empty(), category_name, category_color,
                            display_name, auto, origin_node_id,
                        };
                        writer.write_message(&msg, Some(&payload)).await?;
                    }
                    Some(ControlMsg::RequestClip) => {
                        writer.write_message(&LanMessage::ClipRequest, None).await?;
                    }
                    None => {
                        return writer.write_message(&LanMessage::Disconnect, None).await;
                    }
                },
                reply = reply_rx.recv() => {
                    let Some((msg, payload)) = reply else { return Ok(()) };
                    writer.write_message(&msg, payload.as_deref()).await?;
                }
                addr = async {
                    match &mut addresses {
                        Some(watch) => watch.updated().await.ok(),
                        None => std::future::pending().await,
                    }
                } => {
                    if let Some(addr) = addr {
                        writer.write_message(&address_message(addr), None).await?;
                    } else {
                        addresses = None;
                    }
                }
                _ = heartbeat.tick() => {
                    writer.write_message(&LanMessage::Ping, None).await?;
                }
            }
        }
    };
    // Cancellation ends the entire stream, never a partial frame followed by another job.
    tokio::select! {
        _ = reader_task.join_next() => {},
        _ = &mut dead => {},
        _ = write_loop => {},
    }
    eprintln!("[lan-sync] 会话结束：{peer_label}");
}

fn address_message(addr: iroh::EndpointAddr) -> LanMessage {
    LanMessage::PeerAddresses {
        relay_url: addr.relay_urls().next().map(ToString::to_string),
        direct_addrs: addr.ip_addrs().take(8).map(ToString::to_string).collect(),
    }
}

async fn send_category<W: AsyncWrite + Unpin>(
    writer: &mut FrameWriter<W>,
    category_name: String,
    category_color: String,
    items: &[crate::models::CategoryItem],
    written: &mut [bool],
) -> Result<(), String> {
    writer
        .write_message(
            &LanMessage::CategoryBatchStart {
                category_name,
                category_color: Some(category_color),
                item_count: items.len() as u32,
            },
            None,
        )
        .await?;
    for (item, ok) in items.iter().zip(written) {
        let clip_type = item.clip_type.clone();
        let text = item.text.clone();
        let content_type = clip_type.clone();
        let payload = tokio::task::spawn_blocking(move || {
            crate::lan_sync::registry::build_send_payload(&content_type, &text)
        })
        .await;
        let Ok(Ok(payload)) = payload else { continue };
        if payload.is_empty() || payload.len() > crate::lan_sync::protocol::LAN_MAX_PAYLOAD {
            continue;
        }
        let msg = LanMessage::ClipPush {
            clip_type,
            empty: false,
            category_name: None,
            category_color: None,
            display_name: item.display_name.clone(),
            auto: false,
            origin_node_id: None,
        };
        writer.write_message(&msg, Some(&payload)).await?;
        *ok = true;
    }
    writer
        .write_message(&LanMessage::CategoryBatchEnd, None)
        .await
}
