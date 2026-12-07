//! Sends manual jobs and best-effort automatic pushes through each session's bounded queue.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinSet;

use crate::events::{DeviceCategorySent, EVENT_DEVICE_CATEGORY_SENT};
use crate::lan_sync::autopush::fan_out_targets;
use crate::lan_sync::protocol::{LAN_BATCH_MAX_ITEMS, LAN_MAX_PAYLOAD};
use crate::lan_sync::ControlMsg;
use crate::models::{AutoSyncMode, CategoryItem, ClipItem, DeviceOnline};
use crate::util::LockRecover;

use super::{build_send_payload, hex_encode_32, DeviceLinkRegistry};

impl DeviceLinkRegistry {
    fn online_targets(
        &self,
        target: Option<&str>,
    ) -> Result<Vec<(String, mpsc::Sender<ControlMsg>)>, String> {
        let links = self.inner.links.lock_recover("links");
        let targets: Vec<_> = links
            .iter()
            .filter(|(id, link)| {
                link.status == DeviceOnline::Connected && target.is_none_or(|target| *id == target)
            })
            .filter_map(|(id, link)| Some((id.clone(), link.control_tx.as_ref()?.clone())))
            .collect();
        if targets.is_empty() {
            Err("没有在线的目标设备".into())
        } else {
            Ok(targets)
        }
    }

    /// Returns the number of queues that accepted this clip, not a delivery receipt.
    pub(crate) async fn send_raw(
        &self,
        target: Option<&str>,
        clip_type: &str,
        payload: &[u8],
        category_name: Option<&str>,
        category_color: Option<&str>,
        display_name: Option<&str>,
    ) -> Result<u32, String> {
        if payload.len() > LAN_MAX_PAYLOAD {
            return Err("内容超出同步单帧上限".into());
        }
        let targets = self.online_targets(target)?;
        let mut submissions = JoinSet::new();
        for (_, tx) in targets {
            let msg = ControlMsg::SendClip {
                clip_type: clip_type.into(),
                payload: payload.to_vec(),
                category_name: category_name.map(str::to_owned),
                category_color: category_color.map(str::to_owned),
                display_name: display_name.map(str::to_owned),
                auto: false,
                origin_node_id: None,
            };
            submissions.spawn(async move { tx.send(msg).await.is_ok() });
        }
        let mut queued = 0;
        while let Some(result) = submissions.join_next().await {
            if matches!(result, Ok(true)) {
                queued += 1;
            }
        }
        if queued == 0 {
            Err("目标会话已关闭，未能加入发送队列".into())
        } else {
            Ok(queued)
        }
    }

    /// Counts items written to at least one local session stream; no remote save is implied.
    pub(crate) async fn send_category(
        &self,
        target: Option<&str>,
        category_id: &str,
    ) -> Result<(String, u32, u32), String> {
        let targets = self.online_targets(target)?;
        let (category, items) = {
            let conn = self.inner.store.connect()?;
            let category = self
                .inner
                .store
                .get_category_with_conn(&conn, category_id)?;
            let items = self
                .inner
                .store
                .list_category_items_for_category_with_conn(&conn, category_id)?;
            (category, items)
        };
        if items.is_empty() || items.len() > LAN_BATCH_MAX_ITEMS as usize {
            return Err("分组为空或条目数超出单次发送上限".into());
        }
        let item_count = items.len();
        let items: Arc<[CategoryItem]> = items.into();
        let mut submissions = JoinSet::new();
        for (id, tx) in targets {
            let (written, result) = oneshot::channel();
            let job = ControlMsg::SendCategory {
                category_name: category.name.clone(),
                category_color: category.color.clone(),
                items: items.clone(),
                written,
            };
            submissions.spawn(async move {
                if tx.send(job).await.is_err() {
                    return None;
                }
                drop(tx);
                Some((id, result.await.unwrap_or_default()))
            });
        }
        let mut any_accepted = false;
        let mut written_any = vec![false; item_count];
        while let Some(result) = submissions.join_next().await {
            let Ok(Some((node_id, written))) = result else {
                continue;
            };
            any_accepted = true;
            let sent = written.iter().filter(|&&ok| ok).count() as u32;
            for (any, ok) in written_any.iter_mut().zip(written) {
                *any |= ok;
            }
            self.emit(
                EVENT_DEVICE_CATEGORY_SENT,
                &DeviceCategorySent {
                    node_id,
                    category_name: category.name.clone(),
                    sent,
                    failed: item_count as u32 - sent,
                },
            );
        }
        if !any_accepted {
            return Err("目标会话已关闭，未能加入发送队列".into());
        }
        let sent = written_any.into_iter().filter(|&ok| ok).count() as u32;
        Ok((category.name, sent, item_count as u32 - sent))
    }

    pub(crate) async fn request_clip(&self, node_id: &str) -> Result<(), String> {
        let (_, tx) = self
            .online_targets(Some(node_id))?
            .into_iter()
            .next()
            .ok_or_else(|| "目标设备不在线".to_string())?;
        tx.send(ControlMsg::RequestClip)
            .await
            .map_err(|_| "目标会话已关闭".into())
    }

    // —— 捕获即扇出（Spec 2 发送侧）——

    /// 捕获即扇出（spec §1）：master 开关 → recent 命中跳过（回环第一道）→
    /// 无在线候选跳过 → payload 构建（超限跳过）→ 在线目标两段式过滤 →
    /// try_send（队列满或会话关闭时丢弃计数，绝不阻塞捕获）。
    /// Err 仅在 payload 构建失败时返回；其余抑制路径一律静默 Ok
    /// （同步不得拖垮捕获路径）。
    pub(crate) async fn fan_out_auto(&self, clip: &ClipItem) -> Result<(), String> {
        // 闸门 1：master 总开关关闭——短路在 payload 构建之前（不读图片文件）。
        let settings = self.inner.store.auto_push_settings()?;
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
