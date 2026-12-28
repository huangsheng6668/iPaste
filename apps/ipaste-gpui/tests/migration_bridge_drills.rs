//! Phase 5 Task 4 & Task 6：一次性 v1.12.1 迁移交接演练、故障阻断恢复演练与 Canary 隐私零泄漏审计。
//!
//! 全部测试仅运行于临时目录 + 内存凭据库，绝不触碰宿主机 `%APPDATA%\com.ipaste.desktop`、
//! 系统凭据管理器、真实剪贴板或真实网络端点。

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use ipaste_core::credentials::{
    CredentialSlot, CredentialStore, InMemoryCredentialStore, LEGACY_OPENAI_OCR_PROFILE_ID,
};
use ipaste_core::error::AppError;
use ipaste_core::model::CapturedClipboardItem;
use ipaste_core::store::backup::{
    create_verified_handoff_backup, restore_verified_backup, verify_database_integrity_readonly,
};
use ipaste_core::store::{Store, StorePaths};
use ipaste_core::util::hash_text;
use ipaste_gpui::{AppBootstrap, NativeAppConfig};
use ipaste_platform::instance::{LegacyProcessProbe, MigrationLease, SingleInstanceLock};
use ipaste_platform::native_capture::UnsupportedScreenshotPort;
use ipaste_platform::paths::{AppPaths, DataProfile, PRODUCTION_BUNDLE_ID};
use ipaste_platform::permissions::StaticPermissionPort;
use ipaste_platform::ports::{
    NoopClipboardPort, NoopHotkeyPort, NoopPastePort, NoopScreenCapturePort, PlatformPorts,
};
use ipaste_sync::cloud::service::{CloudSyncService, KeyUpdate};
use ipaste_sync::lan::identity::load_or_create_device_secret;
use ipaste_updater::install::{AlwaysHealthyProbe, InstallTarget, StagedInstaller};
use ipaste_updater::verify::{verify_staged_artifact, ArtifactVerifier, VerifyError};
use rusqlite::{params, Connection};
use tempfile::TempDir;

struct FixedLegacyProbe(bool);

impl LegacyProcessProbe for FixedLegacyProbe {
    fn is_legacy_process_running(
        &self,
        _data_root: &Path,
        _legacy_identity: &str,
    ) -> Result<bool, AppError> {
        Ok(self.0)
    }
}

fn make_ports(creds: Arc<InMemoryCredentialStore>, legacy_running: bool) -> PlatformPorts {
    PlatformPorts {
        credentials: creds,
        legacy_probe: Arc::new(FixedLegacyProbe(legacy_running)),
        clipboard: Arc::new(NoopClipboardPort),
        paste: Arc::new(NoopPastePort),
        hotkeys: Arc::new(NoopHotkeyPort),
        screen_capture: Arc::new(NoopScreenCapturePort),
        screenshot: Arc::new(UnsupportedScreenshotPort),
        permissions: Arc::new(StaticPermissionPort::default()),
    }
}

fn prod_paths(root: &Path) -> AppPaths {
    AppPaths {
        profile: DataProfile::Production,
        db_path: root.join("ipaste.sqlite3"),
        image_dir: root.join("clip-images"),
        ocr_dir: root.join("ocr"),
        backup_dir: root.join("migration-backups"),
        data_root: root.to_path_buf(),
    }
}

fn prod_config() -> NativeAppConfig {
    NativeAppConfig {
        product_name: "iPaste".into(),
        bundle_id: PRODUCTION_BUNDLE_ID.into(),
        version: env!("CARGO_PKG_VERSION").into(),
        target: "x86_64-pc-windows-msvc".into(),
        minimum_os_version: "10.0.15063".into(),
        release_channel: "native-gpui".into(),
        data_profile: DataProfile::Production,
    }
}

fn seed_v1_12_1_fixture(root: &Path, creds: &Arc<InMemoryCredentialStore>) {
    fs::create_dir_all(root.join("clip-images")).unwrap();
    let db_path = root.join("ipaste.sqlite3");

    // 1. 写入 v1.12.1 遗留动作表与原始运行记录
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
            INSERT INTO automations VALUES ('act-1', 'Legacy Shell', 'echo test', 'h0', '2025-06-01 08:00:00');
            INSERT INTO automation_runs VALUES ('run-1', 'act-1', 'running', 'untouched-stdout', '2025-06-01 08:00:02');",
        )
        .unwrap();
    }

    // 2. 通过共享 Store 写入历史、图片、分类快照与脱敏凭据替身
    let store = Store::open(
        StorePaths::new(db_path.clone(), root.join("clip-images")),
        creds.clone(),
    )
    .unwrap();

    let (txt_clip, _, _) = store
        .insert_captured_item(CapturedClipboardItem {
            clip_type: "text".into(),
            content_hash: hash_text("v1.12.1-fixture-text"),
            preview_text: "v1.12.1-fixture-text".into(),
            text: "v1.12.1-fixture-text".into(),
            image_bytes: None,
            display_name: None,
        })
        .unwrap();
    let (img_clip, _, _) = store
        .insert_captured_item(CapturedClipboardItem {
            clip_type: "image".into(),
            content_hash: hash_text("v1.12.1-fixture-png"),
            preview_text: "image".into(),
            text: String::new(),
            image_bytes: Some(b"\x89PNG\r\n\x1a\nfixture-image-bytes".to_vec()),
            display_name: None,
        })
        .unwrap();

    let cat = store
        .create_category("Migrated Snippets".into(), "#0d9488".into())
        .unwrap();
    store.save_clip_to_category(&txt_clip.id, &cat.id).unwrap();
    store.save_clip_to_category(&img_clip.id, &cat.id).unwrap();

    creds
        .write_api_key(&CredentialSlot::CloudSyncApiKey, "CANARY_CLOUD_KEY_FIXTURE")
        .unwrap();
    creds
        .write_api_key(
            &CredentialSlot::OpenAiOcrProfileKey {
                profile_id: LEGACY_OPENAI_OCR_PROFILE_ID.into(),
            },
            "CANARY_OCR_KEY_FIXTURE",
        )
        .unwrap();
    creds
        .create_device_identity_if_absent(&"a".repeat(64))
        .unwrap();
}

#[test]
fn disposable_v1_12_1_fixture_handoff_and_backward_bridge_safety() {
    let dir = TempDir::new().unwrap();
    let prod_root = dir.path().join("prod-profile");
    let backup_root = dir.path().join("handoff-backup");
    let creds = Arc::new(InMemoryCredentialStore::new());

    seed_v1_12_1_fixture(&prod_root, &creds);

    // 1. 迁移租约保护下完成旧格式一致性备份并移交租约给原生 GPUI
    let lease = MigrationLease::acquire(&prod_root, "legacy-bridge-installer").unwrap();
    let report = create_verified_handoff_backup(
        &prod_root.join("ipaste.sqlite3"),
        &prod_root.join("clip-images"),
        &backup_root,
    )
    .unwrap();
    assert_eq!(report.copied_images, 1);
    verify_database_integrity_readonly(&report.backup_db_path).unwrap();
    let _lease_path = lease.handoff_to_successor();
    assert!(MigrationLease::is_held(&prod_root));

    // 2. 原生 GPUI 接管启动：释放移交的迁移租约，承接全部历史、分类与身份
    let ctx = AppBootstrap::start_with_paths(
        prod_config(),
        prod_paths(&prod_root),
        make_ports(creds.clone(), false),
    )
    .expect("原生 GPUI 生产交接启动应成功");
    assert!(
        !MigrationLease::is_held(&prod_root),
        "原生 GPUI 成功打开 Store 后必须释放移交的 MigrationLease"
    );

    let snap = ctx.commands().snapshot().recv().unwrap();
    assert_eq!(snap.page.clips.len(), 2);
    assert_eq!(snap.categories.len(), 1);
    assert_eq!(snap.categories[0].name, "Migrated Snippets");

    // 确认设置脱敏，绝无明文 Canary 密钥
    let settings_json = serde_json::to_string(&snap.settings).unwrap();
    assert!(!settings_json.contains("CANARY_CLOUD_KEY_FIXTURE"));
    assert!(!settings_json.contains("CANARY_OCR_KEY_FIXTURE"));

    // 同秒捕获时图片可能排在首行。只允许编辑文本，重新打开后还要能读到原图片路径。
    let text = snap
        .page
        .clips
        .iter()
        .find(|c| c.clip_type == "text")
        .unwrap();
    let image = snap
        .page
        .clips
        .iter()
        .find(|c| c.clip_type == "image")
        .unwrap();
    let new_item = ctx
        .commands()
        .update_clip_content(
            text.id.clone(),
            ipaste_core::model::CollectionKind::History,
            "native-gpui-updated-content".into(),
        )
        .recv()
        .unwrap();
    assert_eq!(new_item.text, "native-gpui-updated-content");
    ctx.shutdown();

    // 3. 向后数据安全：无动作过渡桥再次打开被原生 GPUI 更新后的库，新数据与旧动作表均完整无损
    let bridge_store = Store::open(
        StorePaths::new(
            prod_root.join("ipaste.sqlite3"),
            prod_root.join("clip-images"),
        ),
        creds.clone(),
    )
    .unwrap();
    let bridge_page = bridge_store.list_clips_page(0, 20, "", "all").unwrap();
    assert!(bridge_page
        .clips
        .iter()
        .any(|c| c.id == text.id && c.text == "native-gpui-updated-content"));
    assert!(bridge_page.clips.iter().any(|c| c == image));

    let conn = bridge_store.connect().unwrap();
    let (status, stdout, started_at): (String, String, String) = conn
        .query_row(
            "SELECT status, stdout, started_at FROM automation_runs WHERE id = 'run-1'",
            params![],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(status, "running");
    assert_eq!(stdout, "untouched-stdout");
    assert_eq!(started_at, "2025-06-01 08:00:02");
    assert_eq!(
        creds.read_device_identity().unwrap().as_deref(),
        Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
    );
}

#[test]
fn handoff_failure_drills_abort_safely_and_keep_prior_data_intact() {
    let dir = TempDir::new().unwrap();
    let prod_root = dir.path().join("prod-profile");
    let backup_root = dir.path().join("good-backup");
    let creds = Arc::new(InMemoryCredentialStore::new());
    seed_v1_12_1_fixture(&prod_root, &creds);

    // 先做一份已验证基线备份，供后续损坏恢复演练
    create_verified_handoff_backup(
        &prod_root.join("ipaste.sqlite3"),
        &prod_root.join("clip-images"),
        &backup_root,
    )
    .unwrap();

    // Drill 1: 旧版进程仍在运行 → 必须阻断启动，绝不打开库或释放租约
    let lease = MigrationLease::acquire(&prod_root, "drill").unwrap();
    let err = AppBootstrap::start_with_paths(
        prod_config(),
        prod_paths(&prod_root),
        make_ports(creds.clone(), true),
    )
    .err()
    .expect("旧进程运行中必须阻断交接");
    assert_eq!(err.code(), "legacy_process_running");
    assert!(MigrationLease::is_held(&prod_root));

    // Drill 2: MigrationLease 冲突 → 第二次获取必须报错
    let lease_conflict = MigrationLease::acquire(&prod_root, "second-installer")
        .expect_err("并发迁移租约必须被拒绝");
    assert_eq!(lease_conflict.code(), "migration_lease_busy");
    drop(lease);

    // Drill 3: 实例锁冲突 → 阻止启动
    let held_lock = SingleInstanceLock::acquire(&prod_root, PRODUCTION_BUNDLE_ID).unwrap();
    let err = AppBootstrap::start_with_paths(
        prod_config(),
        prod_paths(&prod_root),
        make_ports(creds.clone(), false),
    )
    .err()
    .expect("同身份实例锁冲突必须阻断");
    assert_eq!(err.code(), "instance_lock_busy");
    drop(held_lock);

    // Drill 4: 引用图片缺失 → 一致性备份中止报错
    let bad_backup_dir = dir.path().join("broken-img-backup");
    let broken_img_dir = dir.path().join("empty-images");
    fs::create_dir_all(&broken_img_dir).unwrap();
    assert!(create_verified_handoff_backup(
        &prod_root.join("ipaste.sqlite3"),
        &broken_img_dir,
        &bad_backup_dir,
    )
    .is_err());

    // Drill 5: Preview 永久隔离，绝不触碰生产数据目录
    let preview_dir = dir.path().join("preview-isolated");
    let preview_ctx = AppBootstrap::start(
        NativeAppConfig::preview_isolated(preview_dir.clone()),
        make_ports(Arc::new(InMemoryCredentialStore::new()), false),
    )
    .unwrap();
    assert_eq!(preview_ctx.paths().data_root, preview_dir);
    assert_ne!(preview_ctx.paths().data_root, prod_root);
    preview_ctx.shutdown();

    // Drill 6: 凭据库不可用 → 主设置安全降级且不泄密，敏感凭据服务 fail closed 且不覆盖旧身份
    creds.set_forced_error(Some("keyring locked".into()));
    let store = Store::open(
        StorePaths::new(
            prod_root.join("ipaste.sqlite3"),
            prod_root.join("clip-images"),
        ),
        creds.clone(),
    )
    .unwrap();
    let degraded = store.settings().unwrap();
    assert!(degraded.cloud.api_key.is_empty());
    let creds_dyn: Arc<dyn CredentialStore> = creds.clone();
    assert!(load_or_create_device_secret(&creds_dyn).is_err());
    let cloud_svc =
        CloudSyncService::new(creds_dyn, Duration::from_secs(2), Duration::from_secs(2)).unwrap();
    assert!(cloud_svc.settings_view().is_err());
    drop(store);
    creds.set_forced_error(None);
    // 凭据库恢复后既有设备身份与 API Key 均完好无损
    assert_eq!(
        creds.read_device_identity().unwrap().as_deref(),
        Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
    );
    assert_eq!(
        creds
            .read_api_key(&CredentialSlot::CloudSyncApiKey)
            .unwrap()
            .as_deref(),
        Some("CANARY_CLOUD_KEY_FIXTURE")
    );

    // Drill 7: 生产库字节损坏 → 只读完整性校验失败，但可从已验证备份完整恢复到新目录
    fs::write(prod_root.join("ipaste.sqlite3"), b"NOT_A_VALID_SQLITE_DB").unwrap();
    assert!(verify_database_integrity_readonly(&prod_root.join("ipaste.sqlite3")).is_err());
    assert!(AppBootstrap::start_with_paths(
        prod_config(),
        prod_paths(&prod_root),
        make_ports(creds.clone(), false),
    )
    .is_err());

    let restore_root = dir.path().join("restored-from-backup");
    let restored = restore_verified_backup(&backup_root, &restore_root).unwrap();
    assert_eq!(restored.copied_images, 1);
    let recovered_ctx = AppBootstrap::start_with_paths(
        prod_config(),
        prod_paths(&restore_root),
        make_ports(creds, false),
    )
    .unwrap();
    let recovered_snap = recovered_ctx.commands().snapshot().recv().unwrap();
    assert_eq!(recovered_snap.page.clips.len(), 2);
    recovered_ctx.shutdown();
}

struct CanaryStubVerifier;

impl ArtifactVerifier for CanaryStubVerifier {
    fn verify(
        &self,
        expected_version: &str,
        _artifact_bytes: &[u8],
        _signature_text: &str,
    ) -> Result<String, VerifyError> {
        Ok(expected_version.to_string())
    }
}

#[test]
fn canary_privacy_audit_has_zero_leaks_across_settings_receipts_and_errors() {
    let dir = TempDir::new().unwrap();
    let canary_cloud = "CANARY_CLOUD_KEY_918273";
    let canary_ocr = "CANARY_OCR_KEY_645321";
    let canary_device_secret = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let canary_clip = "CANARY_CLIPBOARD_SECRET_TEXT";

    let creds = Arc::new(InMemoryCredentialStore::new());
    creds
        .write_api_key(&CredentialSlot::CloudSyncApiKey, canary_cloud)
        .unwrap();
    creds
        .write_api_key(
            &CredentialSlot::OpenAiOcrProfileKey {
                profile_id: LEGACY_OPENAI_OCR_PROFILE_ID.into(),
            },
            canary_ocr,
        )
        .unwrap();
    creds
        .create_device_identity_if_absent(canary_device_secret)
        .unwrap();

    let store = Store::open(
        StorePaths::new(dir.path().join("ipaste.sqlite3"), dir.path().join("imgs")),
        creds.clone(),
    )
    .unwrap();
    store
        .insert_captured_item(CapturedClipboardItem {
            clip_type: "text".into(),
            content_hash: hash_text(canary_clip),
            preview_text: canary_clip.into(),
            text: canary_clip.into(),
            image_bytes: None,
            display_name: None,
        })
        .unwrap();

    let settings_dump = serde_json::to_string(&store.settings().unwrap()).unwrap();

    let creds_dyn: Arc<dyn CredentialStore> = creds.clone();
    let identity = load_or_create_device_secret(&creds_dyn).unwrap();
    let identity_debug = format!("{identity:?}");

    let mut cloud_svc =
        CloudSyncService::new(creds_dyn, Duration::from_secs(2), Duration::from_secs(2)).unwrap();
    let cloud_view = cloud_svc
        .save_settings(
            "https://cloud.example.invalid".into(),
            KeyUpdate::KeepExisting,
            true,
        )
        .unwrap();
    let cloud_view_debug = format!("{cloud_view:?}");

    let pkg_path = dir.path().join("update.bin");
    fs::write(&pkg_path, b"verified-bin").unwrap();
    let verified = verify_staged_artifact(&CanaryStubVerifier, pkg_path, "1.13.0", "sig").unwrap();
    let receipt = StagedInstaller::install(
        verified,
        &InstallTarget {
            install_dir: dir.path().join("inst"),
            executable_name: "ipaste-gpui.exe".into(),
            staging_dir: dir.path().join("stg"),
        },
        &AlwaysHealthyProbe,
    )
    .unwrap();
    let receipt_debug = format!("{receipt:?}");

    let audit_corpus =
        format!("{settings_dump}\n{identity_debug}\n{cloud_view_debug}\n{receipt_debug}");
    for canary in [canary_cloud, canary_ocr, canary_device_secret, canary_clip] {
        assert!(
            !audit_corpus.contains(canary),
            "隐私审计发现 Canary 泄漏 `{canary}`，输出摘要：{audit_corpus}"
        );
    }
}
