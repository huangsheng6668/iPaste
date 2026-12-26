//! Foundation Task 8 引导顺序、隔离命名空间、锁竞争、有序关闭、事件队列合并与迟到请求隔离测试。

use std::path::Path;
use std::sync::Arc;

use ipaste_core::credentials::InMemoryCredentialStore;
use ipaste_core::error::AppError;
use ipaste_core::events::AppEvent;
use ipaste_core::model::{CapturedClipboardItem, SettingsPatch};
use ipaste_core::store::Store;
use ipaste_core::util::hash_text;
use ipaste_gpui::{AppBootstrap, EventBus, NativeAppConfig};
use ipaste_platform::instance::{LegacyProcessProbe, SingleInstanceLock};
use ipaste_platform::native_capture::UnsupportedScreenshotPort;
use ipaste_platform::paths::{
    AppPaths, DataProfile, PREVIEW_BUNDLE_ID, PREVIEW_CREDENTIAL_SERVICE, PRODUCTION_BUNDLE_ID,
};
use ipaste_platform::permissions::StaticPermissionPort;
use ipaste_platform::ports::{
    NoopClipboardPort, NoopHotkeyPort, NoopPastePort, NoopScreenCapturePort, PlatformPorts,
};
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

fn make_ports(legacy_running: bool) -> PlatformPorts {
    PlatformPorts {
        credentials: Arc::new(InMemoryCredentialStore::new()),
        legacy_probe: Arc::new(FixedLegacyProbe(legacy_running)),
        clipboard: Arc::new(NoopClipboardPort),
        paste: Arc::new(NoopPastePort),
        hotkeys: Arc::new(NoopHotkeyPort),
        screen_capture: Arc::new(NoopScreenCapturePort),
        screenshot: Arc::new(UnsupportedScreenshotPort),
        permissions: Arc::new(StaticPermissionPort::default()),
    }
}

#[test]
fn preview_bootstrap_resolves_isolated_data_and_keyring_namespace() {
    let dir = TempDir::new().unwrap();
    let config = NativeAppConfig::preview_isolated(dir.path().to_path_buf());
    let ctx = AppBootstrap::start(config, make_ports(false)).expect("Preview 启动应成功");

    assert_eq!(ctx.config().bundle_id, PREVIEW_BUNDLE_ID);
    assert_eq!(
        ctx.paths().profile.credential_service(),
        PREVIEW_CREDENTIAL_SERVICE
    );
    assert_eq!(ctx.paths().data_root, dir.path());

    let snapshot = ctx.commands().snapshot().recv().unwrap();
    assert_eq!(snapshot.page.clips.len(), 0);
    ctx.shutdown();
}

#[test]
fn legacy_installed_process_aborts_before_store_open() {
    let dir = TempDir::new().unwrap();
    let config = NativeAppConfig::preview_isolated(dir.path().to_path_buf());
    let err = AppBootstrap::start(config, make_ports(true))
        .err()
        .expect("旧进程运行中必须中止启动");
    assert_eq!(err.code(), "legacy_process_running");
    assert!(
        !dir.path().join("ipaste.sqlite3").exists(),
        "旧进程阻塞时不得打开或创建数据库"
    );
}

#[test]
fn lock_contention_starts_no_background_services() {
    let dir = TempDir::new().unwrap();
    let _existing = SingleInstanceLock::acquire(dir.path(), PREVIEW_BUNDLE_ID).unwrap();

    let config = NativeAppConfig::preview_isolated(dir.path().to_path_buf());
    let err = AppBootstrap::start(config, make_ports(false))
        .err()
        .expect("实例锁冲突必须失败");
    assert_eq!(err.code(), "instance_lock_busy");
    assert!(
        !dir.path().join("ipaste.sqlite3").exists(),
        "锁冲突时不得打开或创建数据库"
    );
}

#[test]
fn app_context_shuts_down_workers_before_store_and_is_idempotent() {
    let dir = TempDir::new().unwrap();
    let config = NativeAppConfig::preview_isolated(dir.path().to_path_buf());
    let ctx = AppBootstrap::start(config, make_ports(false)).unwrap();

    let updated = ctx
        .commands()
        .update_settings(SettingsPatch {
            retention_days: Some(90),
            ..Default::default()
        })
        .recv()
        .unwrap();
    assert_eq!(updated.retention_days, 90);

    ctx.shutdown();
    let trace_first = ctx.shutdown_trace();
    assert_eq!(
        trace_first,
        vec![
            "stop_ingress",
            "unregister_platform",
            // 同步的后台任务仍在读写 Store，必须先于 worker 与 Store 停止。
            "sync_stopped",
            "worker_stopped",
            "store_dropped",
            "lock_released"
        ]
    );

    // 重复 shutdown 必须幂等
    ctx.shutdown();
    assert_eq!(ctx.shutdown_trace(), trace_first);

    // 关闭后新请求直接被拒
    let after_err = ctx.commands().snapshot().recv().unwrap_err();
    assert_eq!(after_err.code(), "internal");
}

#[test]
fn old_and_new_entrypoints_share_clip_store_contract() {
    let dir = TempDir::new().unwrap();
    let creds = Arc::new(InMemoryCredentialStore::new());
    let paths = AppPaths::for_profile(DataProfile::Isolated(dir.path().to_path_buf())).unwrap();

    // 模拟旧壳（或共享核心调用方）写入历史，关闭后由 GPUI 入口通过 AppBootstrap 读取
    {
        let core_store = Store::open(paths.store_paths(), creds.clone()).unwrap();
        core_store
            .insert_captured_item(CapturedClipboardItem {
                clip_type: "text".into(),
                content_hash: hash_text("shared-across-entrypoints"),
                preview_text: "shared-across-entrypoints".into(),
                text: "shared-across-entrypoints".into(),
                image_bytes: None,
                display_name: None,
            })
            .unwrap();
    }

    let config = NativeAppConfig::preview_isolated(dir.path().to_path_buf());
    let ctx = AppBootstrap::start(config, make_ports(false)).unwrap();
    let snap = ctx.commands().snapshot().recv().unwrap();
    assert_eq!(snap.page.clips.len(), 1);
    assert_eq!(snap.page.clips[0].text, "shared-across-entrypoints");
    ctx.shutdown();
}

#[test]
fn stale_request_result_is_ignored() {
    let dir = TempDir::new().unwrap();
    let config = NativeAppConfig::preview_isolated(dir.path().to_path_buf());
    let ctx = AppBootstrap::start(config, make_ports(false)).unwrap();
    let cmds = ctx.commands();

    // 先登记更高代次 request_id=2，再发迟到 request_id=1
    let newer = cmds.list_history_page(2, 0, 20, String::new(), "all".into());
    let stale = cmds.list_history_page(1, 0, 20, String::new(), "all".into());

    assert!(newer.recv().unwrap().is_some(), "最新代次请求应返回结果");
    assert!(stale.recv().unwrap().is_none(), "迟到代次请求应被静默忽略");
    ctx.shutdown();
}

#[test]
fn event_bus_coalesces_refresh_and_preserves_critical_events_under_overflow() {
    let bus = EventBus::new(2);
    bus.publish(AppEvent::ListRefreshRequested { generation: 1 });
    bus.publish(AppEvent::ListRefreshRequested { generation: 2 });
    bus.publish(AppEvent::ProgressUpdated {
        task: "ocr".into(),
        percent: 10,
    });
    bus.publish(AppEvent::ProgressUpdated {
        task: "ocr".into(),
        percent: 80,
    });
    // 满队下发不可丢弃事件：必须完整保留
    bus.publish(AppEvent::PairApprovalRequired {
        peer_id: "peer-1".into(),
        device_name: "MacBook".into(),
    });
    bus.publish(AppEvent::ErrorRaised {
        request_id: Some(7),
        code: "store_error".into(),
        message: "disk full".into(),
    });

    let drained = bus.drain();
    assert!(
        drained.iter().any(|e| matches!(
            e,
            AppEvent::PairApprovalRequired { peer_id, .. } if peer_id == "peer-1"
        )),
        "配对审批事件在队列溢出时绝不得丢失"
    );
    assert!(
        drained.iter().any(|e| matches!(
            e,
            AppEvent::ErrorRaised {
                request_id: Some(7),
                ..
            }
        )),
        "错误事件在队列溢出时绝不得丢失"
    );
    assert!(bus.coalesced_drop_count() >= 2);
}

#[test]
fn production_bootstrap_refuses_missing_data_root() {
    let dir = TempDir::new().unwrap();
    let missing_root = dir.path().join("nonexistent-prod-root");
    let paths = AppPaths {
        profile: DataProfile::Production,
        db_path: missing_root.join("ipaste.sqlite3"),
        image_dir: missing_root.join("clip-images"),
        ocr_dir: missing_root.join("ocr"),
        backup_dir: missing_root.join("migration-backups"),
        data_root: missing_root.clone(),
    };
    let config = NativeAppConfig {
        product_name: "iPaste".into(),
        bundle_id: PRODUCTION_BUNDLE_ID.into(),
        version: "1.12.1".into(),
        target: "windows-x86_64".into(),
        minimum_os_version: "10.0.15063".into(),
        release_channel: "stable".into(),
        data_profile: DataProfile::Production,
    };

    let err = AppBootstrap::start_with_paths(config, paths, make_ports(false))
        .err()
        .expect("生产目录不存在必须 fail closed");
    assert_eq!(err.code(), "path_resolution");
    assert!(!missing_root.exists());
}
