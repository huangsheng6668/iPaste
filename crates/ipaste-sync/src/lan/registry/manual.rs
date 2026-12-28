//! Explicit, single-recipient sends. A successful enqueue is not a delivery receipt.
use std::collections::HashMap;
use std::sync::Mutex;

use ipaste_core::model::{CollectionKind, DeviceOnline};
use ipaste_core::store::Store;
use tokio::sync::mpsc;

use super::{checked_payload, DeviceLinkRegistry, LinkHandle, LAN_MAX_PAYLOAD};
use crate::lan::{AppErrorExt, ControlMsg, LockRecover};

#[derive(Debug, Clone)]
pub struct ManualClip {
    pub id: String,
    pub category_id: Option<String>,
    pub content_hash: String,
}

impl DeviceLinkRegistry {
    /// Call off the UI and async I/O threads. No database or file work under the link lock.
    pub fn queue_manual(&self, node: &str, item: &ManualClip) -> Result<(), String> {
        queue(&self.inner.store, &self.inner.links, node, item)
    }
}

fn queue(
    store: &Store,
    links: &Mutex<HashMap<String, LinkHandle>>,
    node: &str,
    item: &ManualClip,
) -> Result<(), String> {
    let offline = "目标设备不在线，请重新选择";
    let generation = {
        let links = links.lock_recover("links");
        links
            .get(node)
            .filter(|l| l.status == DeviceOnline::Connected && l.control_tx.is_some())
            .ok_or(offline)?
            .gen
    };
    let stale = "片段已变化或移除，请重新选择";
    let (kind, text, display_name, category) = if let Some(owner) = &item.category_id {
        let saved = store.get_category_item(&item.id).e()?;
        if &saved.category_id != owner || saved.content_hash != item.content_hash {
            return Err(stale.into());
        }
        let category = store.get_category(owner).e()?;
        (
            saved.clip_type,
            saved.text,
            saved.display_name,
            Some(category),
        )
    } else {
        let clip = store
            .get_item(&item.id, CollectionKind::History)
            .e()?
            .ok_or(stale)?;
        if clip.content_hash != item.content_hash {
            return Err(stale.into());
        }
        (clip.clip_type, clip.text, clip.display_name, None)
    };
    let payload = checked_payload(&kind, &text, Some(&item.content_hash))?;
    if payload.len() > LAN_MAX_PAYLOAD {
        return Err("内容超出同步单帧上限".into());
    }
    if store
        .get_paired_device(node)
        .e()?
        .is_none_or(|d| d.revoked_at.is_some())
    {
        return Err("目标设备未配对或已撤销".into());
    }
    let message = ControlMsg::SendClip {
        clip_type: kind,
        payload,
        category_color: category.as_ref().map(|c| c.color.clone()),
        category_name: category.map(|c| c.name),
        display_name,
        auto: false,
        origin_node_id: None,
    };
    let links = links.lock_recover("links");
    let sender = links
        .get(node)
        .filter(|link| link.gen == generation && link.status == DeviceOnline::Connected)
        .and_then(|l| l.control_tx.as_ref())
        .ok_or(offline)?;
    sender.try_send(message).map_err(|error| match error {
        mpsc::error::TrySendError::Full(_) => "发送队列已满，请稍后重试".into(),
        mpsc::error::TrySendError::Closed(_) => offline.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lan::test_support::temp_store;
    use ipaste_core::{
        model::CapturedClipboardItem,
        util::{hash_bytes, hash_text},
    };

    fn link() -> (LinkHandle, mpsc::Receiver<ControlMsg>) {
        let (tx, rx) = mpsc::channel(1);
        (
            LinkHandle {
                gen: 1,
                control_tx: Some(tx),
                status: DeviceOnline::Connected,
                connection: None,
                task: None,
            },
            rx,
        )
    }

    #[test]
    fn manual_send_is_scoped_and_rejects_stale_full_closed_and_revoked_targets() {
        let store = temp_store();
        let (a, mut messages) = link();
        let (b, mut unrelated) = link();
        let links = Mutex::new(HashMap::from([("a".into(), a), ("b".into(), b)]));
        let body = "手动发送";
        let (clip, _, _) = store
            .insert_captured_item(CapturedClipboardItem {
                clip_type: "text".into(),
                content_hash: hash_text(body),
                preview_text: body.into(),
                text: body.into(),
                image_bytes: None,
                display_name: Some("demo".into()),
            })
            .unwrap();
        let item = ManualClip {
            id: clip.id.clone(),
            category_id: None,
            content_hash: clip.content_hash.clone(),
        };
        assert!(queue(&store, &links, "a", &item).is_err());
        store
            .upsert_paired_device("a", "Device A", None, &[])
            .unwrap();
        assert!(queue(&store, &links, "missing", &item).is_err());
        queue(&store, &links, "a", &item).unwrap();
        assert!(queue(&store, &links, "a", &item).is_err());
        assert!(matches!(messages.try_recv(), Ok(ControlMsg::SendClip {
            auto:false, origin_node_id:None, category_name:None, payload, ..
        }) if payload == body.as_bytes()));
        let cat = store
            .create_category("代码".into(), "#123456".into())
            .unwrap();
        let saved = store.save_clip_to_category(&item.id, &cat.id).unwrap();
        store
            .update_clip_content(&item.id, CollectionKind::History, "changed".into())
            .unwrap();
        assert!(queue(&store, &links, "a", &item).is_err());
        let mut snapshot = ManualClip {
            id: saved.id,
            category_id: Some("wrong".into()),
            content_hash: saved.content_hash,
        };
        assert!(queue(&store, &links, "a", &snapshot).is_err());
        snapshot.category_id = Some(cat.id);
        queue(&store, &links, "a", &snapshot).unwrap();
        assert!(matches!(messages.try_recv(), Ok(ControlMsg::SendClip {
            auto:false, category_name:Some(name), category_color:Some(color), display_name:Some(display), payload, ..
        }) if name == "代码" && color == "#123456" && display == "demo" && payload == body.as_bytes()));
        assert!(unrelated.try_recv().is_err());
        store.revoke_device("a").unwrap();
        assert!(queue(&store, &links, "a", &snapshot).is_err());
        store
            .upsert_paired_device("b", "Device B", None, &[])
            .unwrap();
        drop(unrelated);
        assert!(queue(&store, &links, "b", &snapshot).is_err());
    }

    #[test]
    fn manual_image_sends_bytes_and_rejects_replaced_files() {
        let store = temp_store();
        let bytes = b"test PNG bytes".to_vec();
        let (clip, _, _) = store
            .insert_captured_item(CapturedClipboardItem {
                clip_type: "image".into(),
                content_hash: hash_bytes(&bytes),
                image_bytes: Some(bytes),
                preview_text: "1 x 1".into(),
                text: String::new(),
                display_name: None,
            })
            .unwrap();
        let (device, mut messages) = link();
        let links = Mutex::new(HashMap::from([("a".into(), device)]));
        store
            .upsert_paired_device("a", "Device", None, &[])
            .unwrap();
        let item = ManualClip {
            id: clip.id,
            category_id: None,
            content_hash: clip.content_hash,
        };
        queue(&store, &links, "a", &item).unwrap();
        assert!(
            matches!(messages.try_recv(),Ok(ControlMsg::SendClip { payload,.. })
            if payload.starts_with(b"data:image/png;base64,"))
        );
        std::fs::write(clip.text, b"replacement").unwrap();
        assert!(queue(&store, &links, "a", &item).is_err());
        assert!(messages.try_recv().is_err());
    }
}
