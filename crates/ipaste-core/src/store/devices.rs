//! 跨设备同步用到的存储方法：`paired_devices` 信任表、自动推送与中继设置、接收分组条目入库。
//!
//! SQL 与旧 Tauri 版 `src-tauri/src/store/devices.rs`、`settings/{read,write}.rs`、
//! `categories/received.rs` 逐语句一致——两版应用共用同一个数据库文件。

use chrono::Utc;
use rusqlite::{params, OptionalExtension};

use super::{map_category, map_category_item, Store};
use crate::error::AppError;
use crate::model::{AutoPushSettings, AutoSyncMode, Category, CategoryItem, PairedDevice};
use crate::util::{clean_category_name, clean_display_name, new_id, now};

fn store_err(e: rusqlite::Error) -> AppError {
    AppError::store(e.to_string())
}

/// 从远端收到的一条分组条目。
#[derive(Debug, Clone)]
pub struct ReceivedItem {
    pub clip_type: String,
    pub content_hash: String,
    pub preview_text: String,
    pub text: String,
    pub category_name: String,
    pub category_color: Option<String>,
    pub display_name: Option<String>,
    pub sort_order: Option<i64>,
}

impl Store {
    /// 配对成功时调用：不存在则插入（偏好默认 text_only），存在且未撤销则刷新元数据；
    /// 已撤销的行不复活（撤销后再次配对需先删除记录，防「撤销被配对绕过」）。
    pub fn upsert_paired_device(
        &self,
        node_id: &str,
        device_name: &str,
        relay_url: Option<&str>,
        direct_addrs: &[String],
    ) -> Result<(), AppError> {
        let conn = self.connect()?;
        let addrs_json =
            serde_json::to_string(direct_addrs).map_err(|e| AppError::internal(e.to_string()))?;
        let relay_url = relay_url.filter(|url| !url.is_empty());
        // 一条语句完成「插入或刷新」：并发配对不会撞主键，已撤销的行不会被改动。
        conn.execute(
            "INSERT INTO paired_devices
                (node_id, device_name, relay_url, direct_addrs, auto_sync_mode, recv_auto_sync_mode, added_at, last_seen_at)
             VALUES (?1, ?2, ?3, ?4, 'text_only', 'text_only', ?5, ?5)
             ON CONFLICT(node_id) DO UPDATE SET
                device_name = excluded.device_name,
                relay_url = COALESCE(excluded.relay_url, paired_devices.relay_url),
                direct_addrs = COALESCE(NULLIF(excluded.direct_addrs, '[]'), paired_devices.direct_addrs),
                last_seen_at = excluded.last_seen_at
             WHERE paired_devices.revoked_at IS NULL",
            params![node_id, device_name, relay_url, addrs_json, Utc::now().to_rfc3339()],
        )
        .map(|_| ())
        .map_err(store_err)
    }

    pub fn get_paired_device(&self, node_id: &str) -> Result<Option<PairedDevice>, AppError> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare(
                "SELECT node_id, device_name, relay_url, direct_addrs, auto_sync_mode,
                        recv_auto_sync_mode, added_at, last_seen_at, revoked_at
                 FROM paired_devices WHERE node_id = ?1",
            )
            .map_err(store_err)?;
        let mut rows = stmt
            .query_map(params![node_id], |row| {
                let addrs_json: String = row.get(3)?;
                let auto_mode: String = row.get(4)?;
                let recv_mode: String = row.get(5)?;
                Ok(PairedDevice {
                    node_id: row.get(0)?,
                    device_name: row.get(1)?,
                    relay_url: row.get(2)?,
                    direct_addrs: serde_json::from_str(&addrs_json).unwrap_or_default(),
                    auto_sync_mode: AutoSyncMode::from_db_str(&auto_mode),
                    recv_auto_sync_mode: AutoSyncMode::from_db_str(&recv_mode),
                    added_at: row.get(6)?,
                    last_seen_at: row.get(7)?,
                    revoked_at: row.get(8)?,
                })
            })
            .map_err(store_err)?;
        rows.next().transpose().map_err(store_err)
    }

    pub fn is_trusted(&self, node_id: &str) -> Result<bool, AppError> {
        Ok(self
            .get_paired_device(node_id)?
            .is_some_and(|d| d.revoked_at.is_none()))
    }

    pub fn touch_last_seen(&self, node_id: &str) -> Result<(), AppError> {
        let conn = self.connect()?;
        conn.execute(
            "UPDATE paired_devices SET last_seen_at = ?2 WHERE node_id = ?1",
            params![node_id, Utc::now().to_rfc3339()],
        )
        .map(|_| ())
        .map_err(store_err)
    }

    /// 对端当前没有中继或直连地址时保留上次可用的地址；不会创建或修改已撤销的记录。
    pub fn update_peer_addresses(
        &self,
        node_id: &str,
        relay_url: Option<&str>,
        direct_addrs: &[String],
    ) -> Result<(), AppError> {
        let relay_url = relay_url.filter(|url| !url.is_empty());
        if relay_url.is_none() && direct_addrs.is_empty() {
            return Ok(());
        }
        let conn = self.connect()?;
        let addrs_json =
            serde_json::to_string(direct_addrs).map_err(|e| AppError::internal(e.to_string()))?;
        conn.execute(
            "UPDATE paired_devices
             SET relay_url = COALESCE(?2, relay_url),
                 direct_addrs = COALESCE(NULLIF(?3, '[]'), direct_addrs)
             WHERE node_id = ?1 AND revoked_at IS NULL",
            params![node_id, relay_url, addrs_json],
        )
        .map(|_| ())
        .map_err(store_err)
    }

    pub fn set_auto_sync_mode(&self, node_id: &str, mode: AutoSyncMode) -> Result<(), AppError> {
        let conn = self.connect()?;
        conn.execute(
            "UPDATE paired_devices SET auto_sync_mode = ?2 WHERE node_id = ?1",
            params![node_id, mode.as_db_str()],
        )
        .map(|_| ())
        .map_err(store_err)
    }

    pub fn set_recv_sync_mode(&self, node_id: &str, mode: AutoSyncMode) -> Result<(), AppError> {
        let conn = self.connect()?;
        conn.execute(
            "UPDATE paired_devices SET recv_auto_sync_mode = ?2 WHERE node_id = ?1",
            params![node_id, mode.as_db_str()],
        )
        .map(|_| ())
        .map_err(store_err)
    }

    /// 撤销：软删除，保留行以便静默拒绝该设备重连。
    pub fn revoke_device(&self, node_id: &str) -> Result<(), AppError> {
        let conn = self.connect()?;
        conn.execute(
            "UPDATE paired_devices SET revoked_at = ?2 WHERE node_id = ?1",
            params![node_id, Utc::now().to_rfc3339()],
        )
        .map(|_| ())
        .map_err(store_err)
    }

    /// 彻底删除记录：此后该设备拨号等同陌生设备。
    pub fn delete_device(&self, node_id: &str) -> Result<(), AppError> {
        let conn = self.connect()?;
        conn.execute(
            "DELETE FROM paired_devices WHERE node_id = ?1",
            params![node_id],
        )
        .map(|_| ())
        .map_err(store_err)
    }

    /// 自定义中继地址；None 表示使用默认中继。空白值按未设置处理。
    pub fn sync_relay_url(&self) -> Result<Option<String>, AppError> {
        let conn = self.connect()?;
        Ok(self
            .setting_value_with_conn(&conn, "sync_relay_url")?
            .filter(|value| !value.trim().is_empty()))
    }

    /// 自动推送全局设置。坏值（非 "true"/"false"）回退缺省，不阻断读取。
    pub fn auto_push_settings(&self) -> Result<AutoPushSettings, AppError> {
        let conn = self.connect()?;
        let read_bool = |key: &str, default: bool| -> Result<bool, AppError> {
            Ok(self
                .setting_value_with_conn(&conn, key)?
                .map(|value| value.parse::<bool>().unwrap_or(default))
                .unwrap_or(default))
        };
        Ok(AutoPushSettings {
            master: read_bool("sync_auto_push_master", false)?,
            notify: read_bool("sync_auto_push_notify", false)?,
        })
    }

    /// 更新自动推送全局设置，返回落库后的值。
    pub fn update_auto_push_settings(
        &self,
        master: bool,
        notify: bool,
    ) -> Result<AutoPushSettings, AppError> {
        let mut conn = self.connect()?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(store_err)?;
        for (key, value) in [
            ("sync_auto_push_master", master),
            ("sync_auto_push_notify", notify),
        ] {
            tx.execute(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value.to_string()],
            )
            .map_err(store_err)?;
        }
        tx.commit().map_err(store_err)?;
        Ok(AutoPushSettings { master, notify })
    }

    pub fn category_min_sort_order(&self, category_name: &str) -> Result<i64, AppError> {
        let conn = self.connect()?;
        conn.query_row(
            "SELECT COALESCE(MIN(ci.sort_order), 0)
             FROM categories c
             LEFT JOIN category_items ci ON ci.category_id = c.id
             WHERE c.name = ?1",
            params![category_name],
            |row| row.get(0),
        )
        .map_err(store_err)
    }

    /// 整组发送用：与 `list_category_items` 同一张表，但按创建时间倒序（与旧版发送顺序一致）。
    pub fn list_category_items_for_category_with_conn(
        &self,
        conn: &rusqlite::Connection,
        category_id: &str,
    ) -> Result<Vec<CategoryItem>, AppError> {
        let mut stmt = conn
            .prepare(
                "SELECT id, category_id, clip_snapshot_id, clip_type, content_hash, display_name,
                        preview_text, text, sort_order, created_at, updated_at, sync_state, is_pinned
                 FROM category_items WHERE category_id = ?1
                 ORDER BY is_pinned DESC, sort_order ASC, created_at DESC",
            )
            .map_err(store_err)?;
        let rows = stmt
            .query_map(params![category_id], map_category_item)
            .map_err(store_err)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(store_err)
    }

    pub fn get_category(&self, id: &str) -> Result<Category, AppError> {
        let conn = self.connect()?;
        conn.query_row(
            "SELECT id, name, color, sort_order, created_at, updated_at FROM categories WHERE id = ?1",
            params![id],
            map_category,
        )
        .optional()
        .map_err(store_err)?
        .ok_or_else(|| AppError::not_found("未找到分组"))
    }

    pub fn get_category_item(&self, id: &str) -> Result<CategoryItem, AppError> {
        let conn = self.connect()?;
        conn.query_row(
            "SELECT id, category_id, clip_snapshot_id, clip_type, content_hash, display_name,
                    preview_text, text, sort_order, created_at, updated_at, sync_state, is_pinned
             FROM category_items WHERE id = ?1",
            params![id],
            map_category_item,
        )
        .optional()
        .map_err(store_err)?
        .ok_or_else(|| AppError::not_found("未找到分组条目"))
    }

    /// 接收侧：把收到的条目落到「按名称匹配的同名分组」下，同一分组下相同内容不重复创建。
    /// 分组不存在则新建（颜色用传入值）；对端带显示名而本地同名条目没有时补齐，不覆盖本地命名。
    pub fn insert_received_category_item(
        &self,
        received: ReceivedItem,
    ) -> Result<CategoryItem, AppError> {
        let ReceivedItem {
            clip_type,
            content_hash,
            preview_text,
            text,
            category_name,
            category_color,
            display_name,
            sort_order,
        } = received;
        let category_name = clean_category_name(category_name).map_err(AppError::invalid_input)?;
        let display_name = clean_display_name(display_name).map_err(AppError::invalid_input)?;
        let mut conn = self.connect()?;
        // Immediate：事务先读后写，延迟事务在别的连接抢先写入后会直接报「数据库被锁」，
        // 等待超时也救不回来。
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(store_err)?;
        // 分组名由对端决定：不设上限的话，一个出故障的对端能用海量分组名撑爆用户的分组列表。
        let category_name = if category_exists(&tx, &category_name)? {
            category_name
        } else if count_categories(&tx)? >= MAX_RECEIVED_CATEGORIES {
            DEFAULT_CATEGORY_NAME.to_string()
        } else {
            category_name
        };

        let category: Category = match tx
            .query_row(
                "SELECT id, name, color, sort_order, created_at, updated_at FROM categories WHERE name = ?1",
                params![category_name],
                map_category,
            )
            .optional()
            .map_err(store_err)?
        {
            Some(cat) => cat,
            None => {
                let next_order: i64 = tx
                    .query_row(
                        "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM categories",
                        [],
                        |row| row.get(0),
                    )
                    .map_err(store_err)?;
                let ts = now();
                let cat = Category {
                    id: new_id(),
                    name: category_name.clone(),
                    color: category_color
                        .map(|c| clean_color(&c))
                        .unwrap_or_else(|| "#9CA3AF".to_string()),
                    sort_order: next_order,
                    created_at: ts.clone(),
                    updated_at: ts,
                };
                tx.execute(
                    "INSERT INTO categories (id, name, color, sort_order, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![cat.id, cat.name, cat.color, cat.sort_order, cat.created_at, cat.updated_at],
                )
                .map_err(store_err)?;
                cat
            }
        };

        if let Some(mut existing) = tx
            .query_row(
                "SELECT id, category_id, clip_snapshot_id, clip_type, content_hash, display_name,
                        preview_text, text, sort_order, created_at, updated_at, sync_state, is_pinned
                 FROM category_items WHERE category_id = ?1 AND content_hash = ?2",
                params![category.id, content_hash],
                map_category_item,
            )
            .optional()
            .map_err(store_err)?
        {
            if existing.display_name.is_none() {
                if let Some(name) = display_name.as_deref() {
                    let updated_at = now();
                    tx.execute(
                        "UPDATE category_items SET display_name = ?1, updated_at = ?2 WHERE id = ?3",
                        params![name, updated_at, existing.id],
                    )
                    .map_err(store_err)?;
                    existing.display_name = Some(name.to_string());
                    existing.updated_at = updated_at;
                }
            }
            tx.commit().map_err(store_err)?;
            return Ok(existing);
        }

        // clips.content_hash 是 UNIQUE 的：历史里已有同内容就复用其 id，否则插入一条占位行。
        let ts = now();
        let clip_id: String = match tx
            .query_row(
                "SELECT id FROM clips WHERE content_hash = ?1",
                params![content_hash],
                |row| row.get(0),
            )
            .optional()
            .map_err(store_err)?
        {
            Some(existing_id) => existing_id,
            None => {
                tx.execute(
                    "INSERT INTO clips (id, clip_type, content_hash, display_name, preview_text, text, source_app, last_captured_at, favorite_count, is_pinned)
                     VALUES (?1, ?2, ?3, NULL, ?4, ?5, NULL, ?6, 0, 0)
                     ON CONFLICT(content_hash) DO NOTHING",
                    params![new_id(), clip_type, content_hash, preview_text, text, ts],
                )
                .map_err(store_err)?;
                tx.query_row(
                    "SELECT id FROM clips WHERE content_hash = ?1",
                    params![content_hash],
                    |row| row.get(0),
                )
                .map_err(store_err)?
            }
        };

        let sort_order: i64 = match sort_order {
            Some(order) => order,
            None => tx
                .query_row(
                    "SELECT COALESCE(MIN(sort_order), 0) - 1 FROM category_items WHERE category_id = ?1",
                    params![category.id],
                    |row| row.get(0),
                )
                .map_err(store_err)?,
        };
        let item = CategoryItem {
            id: new_id(),
            category_id: category.id.clone(),
            clip_snapshot_id: clip_id,
            clip_type,
            content_hash,
            display_name,
            preview_text,
            text,
            sort_order,
            created_at: ts.clone(),
            updated_at: ts,
            sync_state: "local".to_string(),
            is_pinned: false,
        };

        tx.execute(
            "INSERT INTO category_items (id, category_id, clip_snapshot_id, clip_type, content_hash, display_name, preview_text, text, sort_order, created_at, updated_at, sync_state, is_pinned)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                item.id,
                item.category_id,
                item.clip_snapshot_id,
                item.clip_type,
                item.content_hash,
                item.display_name,
                item.preview_text,
                item.text,
                item.sort_order,
                item.created_at,
                item.updated_at,
                item.sync_state,
                item.is_pinned
            ],
        )
        .map_err(store_err)?;
        tx.execute(
            "UPDATE clips SET favorite_count = favorite_count + 1 WHERE id = ?1",
            params![item.clip_snapshot_id],
        )
        .map_err(store_err)?;
        tx.commit().map_err(store_err)?;
        Ok(item)
    }
}

/// 对端内容最多能创建的分组数；超出后新条目都放进本机默认分组。
const MAX_RECEIVED_CATEGORIES: i64 = 200;
const DEFAULT_CATEGORY_NAME: &str = "iPaste";

fn category_exists(tx: &rusqlite::Transaction<'_>, name: &str) -> Result<bool, AppError> {
    let found: Option<i64> = tx
        .query_row("SELECT 1 FROM categories WHERE name = ?1", [name], |row| {
            row.get(0)
        })
        .optional()
        .map_err(store_err)?;
    Ok(found.is_some())
}

fn count_categories(tx: &rusqlite::Transaction<'_>) -> Result<i64, AppError> {
    tx.query_row("SELECT COUNT(*) FROM categories", [], |row| row.get(0))
        .map_err(store_err)
}

/// 分组颜色清洗：只接受 #RGB / #RRGGBB，其余回退为默认青绿色。
fn clean_color(color: &str) -> String {
    let color = color.trim();
    if color.starts_with('#')
        && (color.len() == 7 || color.len() == 4)
        && color[1..].chars().all(|c| c.is_ascii_hexdigit())
    {
        color.to_string()
    } else {
        "#0D9488".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::StorePaths;

    fn open() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let paths = StorePaths {
            db_path: dir.path().join("ipaste.sqlite3"),
            image_dir: dir.path().join("clip-images"),
        };
        let store = Store::open(
            paths,
            std::sync::Arc::new(crate::credentials::InMemoryCredentialStore::new()),
        )
        .unwrap();
        (dir, store)
    }

    #[test]
    fn upsert_never_revives_a_revoked_device() {
        let (_dir, store) = open();
        store
            .upsert_paired_device("node-1", "PC", None, &[])
            .unwrap();
        store.revoke_device("node-1").unwrap();
        store
            .upsert_paired_device("node-1", "Renamed", None, &[])
            .unwrap();
        let device = store.get_paired_device("node-1").unwrap().unwrap();
        assert_eq!(device.device_name, "PC");
        assert!(!store.is_trusted("node-1").unwrap());
        store.delete_device("node-1").unwrap();
        assert!(store.get_paired_device("node-1").unwrap().is_none());
    }

    #[test]
    fn modes_and_addresses_persist() {
        let (_dir, store) = open();
        store
            .upsert_paired_device("node-2", "PC", None, &[])
            .unwrap();
        store
            .set_auto_sync_mode("node-2", AutoSyncMode::All)
            .unwrap();
        store
            .set_recv_sync_mode("node-2", AutoSyncMode::Off)
            .unwrap();
        store
            .update_peer_addresses(
                "node-2",
                Some("https://relay.example.com/"),
                &["10.0.0.5:4000".into()],
            )
            .unwrap();
        store.update_peer_addresses("node-2", None, &[]).unwrap();
        let device = store.get_paired_device("node-2").unwrap().unwrap();
        assert_eq!(device.auto_sync_mode, AutoSyncMode::All);
        assert_eq!(device.recv_auto_sync_mode, AutoSyncMode::Off);
        assert_eq!(
            device.relay_url.as_deref(),
            Some("https://relay.example.com/")
        );
        assert_eq!(device.direct_addrs, ["10.0.0.5:4000"]);
        store
            .upsert_paired_device("node-2", "PC", Some(""), &[])
            .unwrap();
        let device = store.get_paired_device("node-2").unwrap().unwrap();
        assert_eq!(
            device.relay_url.as_deref(),
            Some("https://relay.example.com/")
        );
    }

    #[test]
    fn peer_cannot_create_unbounded_categories() {
        let (_dir, store) = open();
        for i in 0..(MAX_RECEIVED_CATEGORIES + 20) {
            store
                .insert_received_category_item(ReceivedItem {
                    clip_type: "text".into(),
                    content_hash: crate::util::hash_text(&format!("clip {i}")),
                    preview_text: "p".into(),
                    text: format!("clip {i}"),
                    category_name: format!("peer category {i}"),
                    category_color: None,
                    display_name: None,
                    sort_order: None,
                })
                .unwrap();
        }
        let names: Vec<String> = store
            .list_categories()
            .unwrap()
            .into_iter()
            .map(|c| c.name)
            .collect();
        assert_eq!(names.len() as i64, MAX_RECEIVED_CATEGORIES + 1);
        assert!(names.iter().any(|n| n == DEFAULT_CATEGORY_NAME));
    }

    #[test]
    fn auto_push_settings_round_trip() {
        let (_dir, store) = open();
        assert!(!store.auto_push_settings().unwrap().master);
        let saved = store.update_auto_push_settings(true, false).unwrap();
        assert!(saved.master);
        assert!(store.auto_push_settings().unwrap().master);
    }

    #[test]
    fn concurrent_delivery_of_the_same_item_stays_idempotent() {
        let (_dir, store) = open();
        let workers: Vec<_> = (0..8)
            .map(|i| {
                let store = store.clone();
                std::thread::spawn(move || {
                    for _ in 0..10 {
                        store
                            .insert_received_category_item(ReceivedItem {
                                clip_type: "text".into(),
                                content_hash: crate::util::hash_text("same clip"),
                                preview_text: "same clip".into(),
                                text: "same clip".into(),
                                category_name: format!("并发分组 {}", i % 2),
                                category_color: None,
                                display_name: None,
                                sort_order: None,
                            })
                            .unwrap_or_else(|e| panic!("并发接收不该失败：{e}"));
                    }
                })
            })
            .collect();
        for worker in workers {
            worker.join().unwrap();
        }
        let conn = store.connect().unwrap();
        for name in ["并发分组 0", "并发分组 1"] {
            let rows: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM category_items ci JOIN categories c ON c.id = ci.category_id
                     WHERE c.name = ?1 AND ci.text = 'same clip'",
                    [name],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(rows, 1, "同一分组下同一内容只能有一行");
        }
    }

    #[test]
    fn received_category_item_is_idempotent_and_finds_existing_clip() {
        let (_dir, store) = open();
        let hash = crate::util::hash_text("hello");
        let item = crate::model::CapturedClipboardItem {
            clip_type: "text".into(),
            content_hash: hash.clone(),
            preview_text: "hello".into(),
            text: "hello".into(),
            image_bytes: None,
            display_name: None,
        };
        let (clip, _, _) = store.insert_captured_item(item).unwrap();
        let first = store
            .insert_received_category_item(ReceivedItem {
                clip_type: "text".into(),
                content_hash: hash.clone(),
                preview_text: "hello".into(),
                text: "hello".into(),
                category_name: "Work".into(),
                category_color: Some("#123456".into()),
                display_name: None,
                sort_order: None,
            })
            .unwrap();
        let again = store
            .insert_received_category_item(ReceivedItem {
                clip_type: "text".into(),
                content_hash: hash,
                preview_text: "hello".into(),
                text: "hello".into(),
                category_name: "Work".into(),
                category_color: None,
                display_name: Some("Named".into()),
                sort_order: None,
            })
            .unwrap();
        assert_eq!(first.id, again.id);
        assert_eq!(again.clip_snapshot_id, clip.id);
        assert_eq!(again.display_name.as_deref(), Some("Named"));
        let category = store.list_categories().unwrap().remove(0);
        assert_eq!(category.color, "#123456");
    }
}
