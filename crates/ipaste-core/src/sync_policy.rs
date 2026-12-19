//! 云同步白名单过滤与 LAN 自动接收门控（核心策略，UI 仅展示状态）。

use crate::model::{
    AutoSyncMode, Category, CategoryItem, CloudPushPayload, PairedDevice, Tombstone,
};

/// 云同步仅允许同步已保存分类中的纯文本/链接/颜色/HTML 条目，
/// 严禁包含自动历史、图片、文件或已退役的动作数据。
pub fn is_cloud_syncable_clip_type(clip_type: &str) -> bool {
    matches!(clip_type, "text" | "link" | "color" | "html")
}

/// 构造严格白名单过滤后的云同步载荷。
pub fn build_filtered_cloud_payload(
    categories: Vec<Category>,
    category_items: Vec<CategoryItem>,
    tombstones: Vec<Tombstone>,
) -> CloudPushPayload {
    let filtered_items = category_items
        .into_iter()
        .filter(|item| is_cloud_syncable_clip_type(&item.clip_type))
        .collect();
    let filtered_tombstones = tombstones
        .into_iter()
        .filter(|t| matches!(t.entity.as_str(), "category" | "category_item"))
        .collect();
    CloudPushPayload {
        categories,
        category_items: filtered_items,
        tombstones: filtered_tombstones,
    }
}

/// 对端自动接收门控（fail closed）：
/// - 总开关关闭 → 拒绝；
/// - 未知设备或已撤销设备 → 拒绝；
/// - 分设备 `recv_auto_sync_mode == Off` → 拒绝；
/// - `TextOnly` 仅放行 `text`/`link`/`color`/`html`，拒绝图片与文件；
/// - 追加复制会话期间禁止自动覆盖本机剪贴板。
pub fn peer_receive_auto_allowed(
    master_enabled: bool,
    device: Option<&PairedDevice>,
    clip_type: &str,
    is_append_session: bool,
) -> bool {
    if !master_enabled || is_append_session {
        return false;
    }
    let Some(device) = device else {
        return false;
    };
    if device.revoked_at.is_some() {
        return false;
    }
    match device.recv_auto_sync_mode {
        AutoSyncMode::Off => false,
        AutoSyncMode::TextOnly => is_cloud_syncable_clip_type(clip_type),
        AutoSyncMode::All => matches!(clip_type, "text" | "link" | "color" | "html" | "image"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_cat_item(id: &str, clip_type: &str) -> CategoryItem {
        CategoryItem {
            id: id.into(),
            category_id: "cat-1".into(),
            clip_snapshot_id: id.into(),
            clip_type: clip_type.into(),
            content_hash: "h".into(),
            display_name: None,
            preview_text: "p".into(),
            text: "t".into(),
            sort_order: 0,
            created_at: "2026-12-20T00:00:00Z".into(),
            updated_at: "2026-12-20T00:00:00Z".into(),
            sync_state: "local".into(),
            is_pinned: false,
        }
    }

    #[test]
    fn cloud_payload_excludes_history_and_images() {
        let payload = build_filtered_cloud_payload(
            vec![],
            vec![
                sample_cat_item("1", "text"),
                sample_cat_item("2", "link"),
                sample_cat_item("3", "image"),
                sample_cat_item("4", "file"),
            ],
            vec![
                Tombstone {
                    entity: "category_item".into(),
                    entity_id: "x".into(),
                    created_at: "2026-12-20T00:00:00Z".into(),
                },
                Tombstone {
                    entity: "clip".into(),
                    entity_id: "h1".into(),
                    created_at: "2026-12-20T00:00:00Z".into(),
                },
            ],
        );
        assert_eq!(payload.category_items.len(), 2);
        assert!(payload
            .category_items
            .iter()
            .all(|i| i.clip_type == "text" || i.clip_type == "link"));
        assert_eq!(payload.tombstones.len(), 1);
        assert_eq!(payload.tombstones[0].entity, "category_item");
    }

    #[test]
    fn peer_receive_gate_fails_closed() {
        let mut device = PairedDevice {
            node_id: "node-1".into(),
            device_name: "Peer".into(),
            relay_url: None,
            direct_addrs: vec![],
            auto_sync_mode: AutoSyncMode::TextOnly,
            recv_auto_sync_mode: AutoSyncMode::TextOnly,
            added_at: "2026-12-20T00:00:00Z".into(),
            last_seen_at: None,
            revoked_at: None,
        };

        assert!(!peer_receive_auto_allowed(
            false,
            Some(&device),
            "text",
            false
        ));
        assert!(!peer_receive_auto_allowed(true, None, "text", false));
        assert!(!peer_receive_auto_allowed(
            true,
            Some(&device),
            "image",
            false
        ));
        assert!(!peer_receive_auto_allowed(
            true,
            Some(&device),
            "text",
            true
        ));
        assert!(peer_receive_auto_allowed(
            true,
            Some(&device),
            "text",
            false
        ));

        device.revoked_at = Some("2026-12-20T00:01:00Z".into());
        assert!(!peer_receive_auto_allowed(
            true,
            Some(&device),
            "text",
            false
        ));
    }
}
