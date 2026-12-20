//! Foundation Task 7 路径解析、跨版本迁移租约、单实例锁与旧进程守卫集成测试。

use std::path::Path;

use ipaste_core::error::AppError;
use ipaste_platform::instance::{
    DefaultLegacyProcessProbe, LegacyProcessGuard, LegacyProcessProbe, MigrationLease,
    SingleInstanceLock,
};
use ipaste_platform::paths::{
    AppPaths, DataProfile, PREVIEW_BUNDLE_ID, PREVIEW_CREDENTIAL_SERVICE, PRODUCTION_BUNDLE_ID,
    PRODUCTION_CREDENTIAL_SERVICE,
};
use tempfile::TempDir;

#[test]
fn path_lookup_failure_does_not_create_database() {
    let err = AppPaths::for_profile_with_base(DataProfile::Production, || None)
        .expect_err("系统目录解析失败必须报错");
    assert_eq!(err.code(), "path_resolution");
}

#[test]
fn preview_and_production_profiles_are_strictly_isolated() {
    let dir = TempDir::new().unwrap();
    let base = dir.path().to_path_buf();

    let prod =
        AppPaths::for_profile_with_base(DataProfile::Production, || Some(base.clone())).unwrap();
    let prev = AppPaths::for_profile_with_base(DataProfile::Preview, || Some(base)).unwrap();

    assert_ne!(prod.data_root, prev.data_root);
    assert_ne!(prod.db_path, prev.db_path);
    assert_eq!(prod.profile.bundle_id(), PRODUCTION_BUNDLE_ID);
    assert_eq!(prev.profile.bundle_id(), PREVIEW_BUNDLE_ID);
    assert_eq!(
        prod.profile.credential_service(),
        PRODUCTION_CREDENTIAL_SERVICE
    );
    assert_eq!(
        prev.profile.credential_service(),
        PREVIEW_CREDENTIAL_SERVICE
    );
    assert!(!prod.db_path.exists(), "for_profile 不得创建数据库");
    assert!(!prev.db_path.exists(), "for_profile 不得创建数据库");
}

#[test]
fn migration_lease_serializes_handoff_and_backup() {
    let dir = TempDir::new().unwrap();

    let lease = MigrationLease::acquire(dir.path(), "maintenance-bridge").unwrap();
    assert!(MigrationLease::is_held(dir.path()));

    // 第二个更新器/安装器在租约持有期间必须被拒
    let err = MigrationLease::acquire(dir.path(), "native-installer").unwrap_err();
    assert_eq!(err.code(), "migration_lease_busy");

    // 移交后 Drop 不释放，直到新 GPUI 显式释放
    let lease_file = lease.handoff_to_successor();
    assert!(lease_file.exists());
    assert!(MigrationLease::is_held(dir.path()));

    MigrationLease::release_handed_off(dir.path()).unwrap();
    assert!(!MigrationLease::is_held(dir.path()));

    // 释放后可重新获取，正常 Drop 自动清理
    let lease2 = MigrationLease::acquire(dir.path(), "second-pass").unwrap();
    drop(lease2);
    assert!(!MigrationLease::is_held(dir.path()));
}

struct StubLegacyProbe {
    running: bool,
}

impl LegacyProcessProbe for StubLegacyProbe {
    fn is_legacy_process_running(
        &self,
        _data_root: &Path,
        _legacy_identity: &str,
    ) -> Result<bool, AppError> {
        Ok(self.running)
    }
}

#[test]
fn legacy_installed_process_blocks_gpui_instance_lock() {
    let dir = TempDir::new().unwrap();
    let probe = StubLegacyProbe { running: true };
    let err = LegacyProcessGuard::ensure_not_running(&probe, dir.path(), PRODUCTION_BUNDLE_ID)
        .unwrap_err();
    assert_eq!(err.code(), "legacy_process_running");

    // 默认探针也会感知同目录下已存在的旧身份锁
    let _legacy_lock = SingleInstanceLock::acquire(dir.path(), PRODUCTION_BUNDLE_ID).unwrap();
    let default_probe = DefaultLegacyProcessProbe;
    let err2 =
        LegacyProcessGuard::ensure_not_running(&default_probe, dir.path(), PRODUCTION_BUNDLE_ID)
            .unwrap_err();
    assert_eq!(err2.code(), "legacy_process_running");
}

#[test]
fn second_instance_lock_is_identity_scoped() {
    let dir = TempDir::new().unwrap();

    let _prod_lock = SingleInstanceLock::acquire(dir.path(), PRODUCTION_BUNDLE_ID).unwrap();
    let second_prod = SingleInstanceLock::acquire(dir.path(), PRODUCTION_BUNDLE_ID).unwrap_err();
    assert_eq!(second_prod.code(), "instance_lock_busy");

    // 不同身份（Preview）可独立获取自己的实例锁，不与 Production 冲突
    let _preview_lock = SingleInstanceLock::acquire(dir.path(), PREVIEW_BUNDLE_ID).unwrap();
}

#[test]
fn stale_dead_pid_lock_is_reclaimed_while_live_pid_remains_blocked() {
    let dir = TempDir::new().unwrap();
    let lock_path = SingleInstanceLock::lock_path(dir.path(), PRODUCTION_BUNDLE_ID);
    // 写入一个必然已退出的超大无效 PID 模拟崩溃残留锁文件
    std::fs::write(
        &lock_path,
        format!("pid=99999999\nidentity={PRODUCTION_BUNDLE_ID}\n"),
    )
    .unwrap();

    // 默认旧进程探针应自动回收死 PID 锁并返回未运行
    let probe = DefaultLegacyProcessProbe;
    assert!(!probe
        .is_legacy_process_running(dir.path(), PRODUCTION_BUNDLE_ID)
        .unwrap());
    assert!(!lock_path.exists());

    // 单实例锁获取时同样应自动回收死 PID 残留锁
    std::fs::write(
        &lock_path,
        format!("pid=99999999\nidentity={PRODUCTION_BUNDLE_ID}\n"),
    )
    .unwrap();
    let live_lock = SingleInstanceLock::acquire(dir.path(), PRODUCTION_BUNDLE_ID).unwrap();
    assert!(lock_path.exists());

    // 存活 PID（当前进程）必须继续严格阻断二次获取
    let busy = SingleInstanceLock::acquire(dir.path(), PRODUCTION_BUNDLE_ID).unwrap_err();
    assert_eq!(busy.code(), "instance_lock_busy");
    drop(live_lock);
}
