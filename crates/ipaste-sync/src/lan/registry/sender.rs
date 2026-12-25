//! 捕获后把新条目尽力推送给各在线设备的会话队列。

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};

use tokio::sync::mpsc;

use crate::lan::autopush::fan_out_targets;
use crate::lan::protocol::LAN_MAX_PAYLOAD;
use crate::lan::{AppErrorExt, ControlMsg, LockRecover};
use ipaste_core::model::{AutoSyncMode, ClipItem, DeviceOnline};

use super::{build_send_payload, hex_encode_32, DeviceLinkRegistry};

impl DeviceLinkRegistry {
    // —— 捕获即扇出（Spec 2 发送侧）——

    /// 捕获即扇出（spec §1）：master 开关 → recent 命中跳过（回环第一道）→
    /// 无在线候选跳过 → payload 构建（超限跳过）→ 在线目标两段式过滤 →
    /// try_send（队列满或会话关闭时丢弃计数，绝不阻塞捕获）。
    /// Err 仅在 payload 构建失败时返回；其余抑制路径一律静默 Ok
    /// （同步不得拖垮捕获路径）。
    pub async fn fan_out_auto(&self, clip: &ClipItem) -> Result<(), String> {
        // 闸门 1：master 总开关关闭——短路在 payload 构建之前（不读图片文件）。
        let settings = self.inner.store.auto_push_settings().e()?;
        if !settings.master {
            return Ok(());
        }
        // 闸门 2：recent 命中（回环窗口内刚从对端收到的内容）——同样短路在
        // payload 构建之前，防回推的同时省掉图片读盘。
        if self.inner.recent.contains(&clip.content_hash) {
            return Ok(());
        }
        // 闸门 3：无在线候选——同样短路在 payload 构建之前（无人在线时不读
        // 图片文件、不做 base64）。auto 推送静默语义，此处静默 Ok（与手动
        // 发送的「没有在线的目标设备」报错口径不同）。
        // 两段式锁纪律：第一段在 links 锁内只收集 Connected 链路的 (node, 控制通道)，
        // 仅 clone sender——锁内无 SQLite/IO（无 await 纪律 + 最小化锁持有）。
        let candidates: Vec<(String, mpsc::Sender<ControlMsg>)> = {
            let links = self.inner.links.lock_recover("links");
            links
                .iter()
                .filter(|(_, handle)| handle.status == DeviceOnline::Connected)
                .filter_map(|(node, handle)| {
                    handle
                        .control_tx
                        .as_ref()
                        .map(|tx| (node.clone(), tx.clone()))
                })
                .collect()
        };
        if candidates.is_empty() {
            return Ok(());
        }
        // payload 规则与手动 send_raw 一致：image = 文件读出转 data url
        // （clip.text 为落盘路径），其余 = text 原文。图片超限在 build_send_payload
        // 内被拒（Err）；文本类超出 LAN_MAX_PAYLOAD 则跳过本次扇出（非错误）。
        let payload = build_send_payload(&clip.clip_type, &clip.text)?;
        if payload.len() > LAN_MAX_PAYLOAD {
            eprintln!(
                "[auto-push] payload 超出单帧上限（{} 字节），跳过本次自动推送",
                payload.len()
            );
            return Ok(());
        }
        // 第二段在锁外查每设备偏好（同步 SQLite），过滤交给纯函数 fan_out_targets。
        // store 无行（如设备刚被删除）按 TextOnly 兜底。
        let modes: Vec<(String, AutoSyncMode)> = candidates
            .iter()
            .map(|(node, _)| {
                let mode = self
                    .inner
                    .store
                    .get_paired_device(node)
                    .ok()
                    .flatten()
                    .map(|device| device.auto_sync_mode)
                    .unwrap_or(AutoSyncMode::TextOnly);
                (node.clone(), mode)
            })
            .collect();
        let allowed: HashSet<String> = fan_out_targets(&modes, &clip.clip_type)
            .into_iter()
            .collect();
        let my_id = hex_encode_32(self.inner.endpoint.id().as_bytes());
        for (node, tx) in candidates {
            if !allowed.contains(&node) {
                continue; // 该设备偏好不接收此类型：不发
            }
            let msg = ControlMsg::SendClip {
                clip_type: clip.clip_type.clone(),
                payload: payload.clone(),
                // 捕获路径无分组/重命名语义（brief 约定）
                category_name: None,
                category_color: None,
                display_name: None,
                auto: true,
                origin_node_id: Some(my_id.clone()),
            };
            // The queue orders auto pushes around whole category jobs.

            let _ = try_send_auto(&tx, msg, &self.inner.auto_dropped);
        }
        Ok(())
    }
}

/// auto 推送丢弃的统一计数 + 日志（队列满/会话已死共用口径）。
fn count_auto_drop(dropped: &AtomicU64, reason: &str) {
    let count = dropped.fetch_add(1, Ordering::Relaxed) + 1;
    eprintln!("[auto-push] {reason}，丢弃第 {count} 条自动推送");
}

/// auto 推送的投递原语：try_send 入队，队列满或会话已死时经 `dropped` 计数
/// 后丢弃并记日志——同步等待容量，是「扇出绝不阻塞捕获」的核心保证
///（fan_out_auto 消费）。返回 true = 已入队。
pub(super) fn try_send_auto(
    tx: &mpsc::Sender<ControlMsg>,
    msg: ControlMsg,
    dropped: &AtomicU64,
) -> bool {
    match tx.try_send(msg) {
        Ok(()) => true,
        Err(_) => {
            count_auto_drop(dropped, "目标队列满或会话已关闭");
            false
        }
    }
}
