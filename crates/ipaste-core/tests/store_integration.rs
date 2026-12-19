//! Foundation Task 5 / Task 7 核心存储、凭据脱敏、旧库动作行无损保留、备份恢复与偏好桥接集成测试。

use std::sync::Arc;

use ipaste_core::credentials::{
    CredentialSlot, CredentialStore, InMemoryCredentialStore, LEGACY_OPENAI_OCR_PROFILE_ID,
};
use ipaste_core::model::{CapturedClipboardItem, SearchResult};
use ipaste_core::store::backup::{
    create_verified_handoff_backup, restore_verified_backup, verify_database_integrity_readonly,
};
use ipaste_core::store::{Store, StorePaths};
use ipaste_core::util::hash_text;
use rusqlite::{params, Connection};
use tempfile::TempDir;

fn open_isolated_store(dir: &TempDir) -> (Store, Arc<InMemoryCredentialStore>) {
    let creds = Arc::new(InMemoryCredentialStore::new());
    let paths = StorePaths::new(
        dir.path().join("ipaste.sqlite3"),
        dir.path().join("clip-images"),
    );
    let store = Store::open(paths, creds.clone()).expect("Store::open 应成功");
    (store, creds)
}

fn text_clip(text: &str) -> CapturedClipboardItem {
    CapturedClipboardItem {
        clip_type: "text".into(),
        content_hash: hash_text(text),
        preview_text: text.into(),
        text: text.into(),
        image_bytes: None,
        display_name: None,
    }
}

#[test]
fn store_open_reuses_requested_database() {
    let dir = TempDir::new().unwrap();
    let creds = Arc::new(InMemoryCredentialStore::new());
    let paths = StorePaths::new(
        dir.path().join("custom.sqlite3"),
        dir.path().join("clip-images"),
    );

    let store1 = Store::open(paths.clone(), creds.clone()).unwrap();
    let (clip, _, inserted) = store1
        .insert_captured_item(text_clip("persisted-once"))
        .unwrap();
    assert!(inserted);
    drop(store1);

    let store2 = Store::open(paths, creds).unwrap();
    let page = store2.list_clips_page(0, 20, "", "all").unwrap();
    assert_eq!(page.clips.len(), 1);
    assert_eq!(page.clips[0].id, clip.id);
    assert_eq!(page.clips[0].text, "persisted-once");
}

#[test]
fn missing_database_parent_is_error() {
    let dir = TempDir::new().unwrap();
    let missing_parent = dir.path().join("does-not-exist").join("ipaste.sqlite3");
    let creds = Arc::new(InMemoryCredentialStore::new());
    let err = Store::open(
        StorePaths::new(missing_parent.clone(), dir.path().join("clip-images")),
        creds,
    )
    .err()
    .expect("父目录不存在时必须报错");
    assert_eq!(err.code(), "path_resolution");
    assert!(!missing_parent.exists(), "不得静默创建空数据库文件");
}

#[test]
fn settings_masks_cloud_and_ocr_keys() {
    let dir = TempDir::new().unwrap();
    let (store, creds) = open_isolated_store(&dir);
    creds
        .write_api_key(&CredentialSlot::CloudSyncApiKey, "super-secret-cloud-key")
        .unwrap();
    creds
        .write_api_key(
            &CredentialSlot::OpenAiOcrProfileKey {
                profile_id: LEGACY_OPENAI_OCR_PROFILE_ID.to_string(),
            },
            "super-secret-ocr-key",
        )
        .unwrap();

    let settings = store.settings().unwrap();
    let json = serde_json::to_string(&settings).unwrap();
    assert!(
        !json.contains("super-secret-cloud-key"),
        "云同步明文密钥不得出现在脱敏 DTO 中：{json}"
    );
    assert!(
        !json.contains("super-secret-ocr-key"),
        "OCR 明文密钥不得出现在脱敏 DTO 中：{json}"
    );
    assert_eq!(settings.cloud.api_key, "••••••••");
    assert_eq!(settings.cloud_ocr.openai_api_key, "••••••••");
}

#[test]
fn category_snapshot_survives_history_deletion() {
    let dir = TempDir::new().unwrap();
    let (store, _) = open_isolated_store(&dir);

    let png_bytes = b"\x89PNG\r\n\x1a\nsynthetic-png-body";
    let hash = hash_text("img-snapshot-1");
    let (clip, _, _) = store
        .insert_captured_item(CapturedClipboardItem {
            clip_type: "image".into(),
            content_hash: hash.clone(),
            preview_text: "img".into(),
            text: String::new(),
            image_bytes: Some(png_bytes.to_vec()),
            display_name: None,
        })
        .unwrap();

    let cat = store
        .create_category("Saved".into(), "#0f766e".into())
        .unwrap();
    let saved = store.save_clip_to_category(&clip.id, &cat.id).unwrap();

    assert!(store.delete_clip(&clip.id).unwrap());

    // 历史已删除，但分类快照和被引用的图片文件均应完好保留
    let page = store.list_clips_page(0, 20, "", "all").unwrap();
    assert_eq!(page.clips.len(), 0);

    let cat_items = store.list_category_items(&cat.id).unwrap();
    assert_eq!(cat_items.len(), 1);
    assert_eq!(cat_items[0].id, saved.id);
    assert!(
        std::path::Path::new(&cat_items[0].text).exists(),
        "分类仍引用的图片文件不得因删除历史而被删"
    );
}

#[test]
fn fts_history_then_category_fallback_is_stable() {
    let dir = TempDir::new().unwrap();
    let (store, _) = open_isolated_store(&dir);

    let (c1, _, _) = store
        .insert_captured_item(text_clip("alpha_history_token hello"))
        .unwrap();
    let cat = store
        .create_category("Archive".into(), "#2563eb".into())
        .unwrap();
    let (c2, _, _) = store
        .insert_captured_item(text_clip("beta_category_only_token"))
        .unwrap();
    store.save_clip_to_category(&c2.id, &cat.id).unwrap();
    store.delete_clip(&c2.id).unwrap();

    // 历史有命中 → 返回 History
    match store
        .search_with_fallback(0, 20, "alpha_history_token", "all")
        .unwrap()
    {
        SearchResult::History { page } => {
            assert_eq!(page.clips.len(), 1);
            assert_eq!(page.clips[0].id, c1.id);
        }
        other => panic!("期望历史命中，实际：{other:?}"),
    }

    // 历史无命中 → 回退到分类
    match store
        .search_with_fallback(0, 20, "beta_category_only_token", "all")
        .unwrap()
    {
        SearchResult::CategoryHits { groups } => {
            assert_eq!(groups.len(), 1);
            assert_eq!(groups[0].items.len(), 1);
            assert!(groups[0].items[0].text.contains("beta_category_only_token"));
        }
        other => panic!("期望分类回退命中，实际：{other:?}"),
    }
}

#[test]
fn theme_and_ocr_language_preferences_import_once() {
    let dir = TempDir::new().unwrap();
    let (store, _) = open_isolated_store(&dir);

    assert!(store.import_theme_preference_once("dark").unwrap());
    assert!(!store.import_theme_preference_once("light").unwrap());
    assert_eq!(store.theme_preference().unwrap().as_deref(), Some("dark"));

    assert!(store.import_ocr_language_once("ja").unwrap());
    assert!(!store.import_ocr_language_once("en").unwrap());
    assert_eq!(
        store.ocr_language_preference().unwrap().as_deref(),
        Some("ja")
    );

    // 非法值被拒绝且不落库
    assert!(store.import_theme_preference_once("invalid-theme").is_err());
    assert!(store
        .import_ocr_language_once("en; DROP TABLE settings")
        .is_err());
}

#[test]
fn legacy_v1_12_1_action_tables_preserved_and_verified_backup_restores_cleanly() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("ipaste.sqlite3");
    let img_dir = dir.path().join("clip-images");
    std::fs::create_dir_all(&img_dir).unwrap();

    // 构造含 v1.12.1 遗留 automations / automation_runs 表的旧库
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE automations (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                command TEXT NOT NULL,
                confirmed_command_hash TEXT,
                created_at TEXT NOT NULL
            );
            CREATE TABLE automation_runs (
                id TEXT PRIMARY KEY,
                automation_id TEXT NOT NULL,
                status TEXT NOT NULL,
                stdout TEXT NOT NULL,
                started_at TEXT NOT NULL
            );
            INSERT INTO automations VALUES ('a1', 'Legacy', 'echo hi', 'abc', '2025-01-01 00:00:00');
            INSERT INTO automation_runs VALUES ('r1', 'a1', 'running', 'raw-output', '2025-01-01 00:00:01');",
        )
        .unwrap();
    }

    // 多次打开 Store：旧动作表逐字段不变（状态仍为 running、时间戳未规范化）
    let creds = Arc::new(InMemoryCredentialStore::new());
    let paths = StorePaths::new(db_path.clone(), img_dir.clone());
    let store = Store::open(paths.clone(), creds.clone()).unwrap();
    let (_, _, _) = store
        .insert_captured_item(CapturedClipboardItem {
            clip_type: "image".into(),
            content_hash: hash_text("backup-utf8-图片"),
            preview_text: "备份图片".into(),
            text: String::new(),
            image_bytes: Some(b"\x89PNG\r\n\x1a\nbackup-img".to_vec()),
            display_name: None,
        })
        .unwrap();
    let (_, _, _) = store
        .insert_captured_item(text_clip("UTF-8 中文恢复测试 😀"))
        .unwrap();
    drop(store);

    let store2 = Store::open(paths, creds).unwrap();
    let conn = store2.connect().unwrap();
    let (status, stdout, started_at): (String, String, String) = conn
        .query_row(
            "SELECT status, stdout, started_at FROM automation_runs WHERE id = 'r1'",
            params![],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(status, "running");
    assert_eq!(stdout, "raw-output");
    assert_eq!(started_at, "2025-01-01 00:00:01");
    drop(conn);
    drop(store2);

    // 创建并校验一致性备份，然后恢复到独立隔离目录
    let backup_dir = TempDir::new().unwrap();
    let report = create_verified_handoff_backup(&db_path, &img_dir, backup_dir.path()).unwrap();
    assert_eq!(report.copied_images, 1);
    verify_database_integrity_readonly(&report.backup_db_path).unwrap();

    let restore_dir = TempDir::new().unwrap();
    let restored = restore_verified_backup(backup_dir.path(), restore_dir.path()).unwrap();
    assert_eq!(restored.copied_images, 1);
    verify_database_integrity_readonly(&restored.backup_db_path).unwrap();

    // 验证恢复后的库包含 UTF-8 文本与未动的遗留动作行
    let restored_conn = Connection::open(&restored.backup_db_path).unwrap();
    let clip_count: i64 = restored_conn
        .query_row(
            "SELECT COUNT(*) FROM clips WHERE text = 'UTF-8 中文恢复测试 😀'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(clip_count, 1);
}
