//! 唯一应用启动引导 `AppBootstrap::start`（Foundation Task 7 / Task 8）。
//!
//! 严格启动顺序（任何一步失败都不得打开数据库、启动 worker、注册热键或启动网络服务）：
//! 1. 解析 profile 数据根（`AppPaths::for_profile`）；
//! 2. 生产模式只读探测已安装旧 Tauri 进程（`LegacyProcessGuard::ensure_not_running`）；
//! 3. 获取当前 product identity 的 `SingleInstanceLock`；
//! 4. 注入 typed `CredentialStore` 并调用 `Store::open`；
//! 5. 若为生产交接且存在移交的 `MigrationLease`，在 Store 成功打开后释放租约；
//! 6. 把 `SingleInstanceLock` 所有权移交进私有 `AppContext::open`。

use std::fs;
use std::sync::Arc;

use ipaste_core::error::AppError;
use ipaste_core::store::Store;
use ipaste_platform::instance::{LegacyProcessGuard, MigrationLease, SingleInstanceLock};
use ipaste_platform::paths::{AppPaths, PRODUCTION_BUNDLE_ID};
use ipaste_platform::ports::PlatformPorts;

use crate::services::{AppContext, NativeAppConfig};

pub struct AppBootstrap;

impl AppBootstrap {
    pub fn start(config: NativeAppConfig, ports: PlatformPorts) -> Result<AppContext, AppError> {
        let paths = AppPaths::for_profile(config.data_profile.clone())?;
        Self::start_with_paths(config, paths, ports)
    }

    pub fn start_with_paths(
        config: NativeAppConfig,
        paths: AppPaths,
        ports: PlatformPorts,
    ) -> Result<AppContext, AppError> {
        // 1. 探测旧版 Tauri 进程（仅对生产身份或同目录旧身份锁做只读检查）
        LegacyProcessGuard::ensure_not_running(
            ports.legacy_probe.as_ref(),
            &paths.data_root,
            PRODUCTION_BUNDLE_ID,
        )?;

        // 2. Preview/Isolated 自动确保隔离根目录存在；Production 要求显式目录或由安装器准备
        if !paths.profile.is_production() {
            fs::create_dir_all(&paths.data_root)
                .map_err(|e| AppError::path_resolution(format!("创建 Preview 目录失败：{e}")))?;
        } else if !paths.data_root.exists() {
            return Err(AppError::path_resolution(format!(
                "生产数据目录不存在（拒绝静默新建空库）：{}",
                paths.data_root.display()
            )));
        }

        // 3. 获取当前身份的 SingleInstanceLock
        let lock = SingleInstanceLock::acquire(&paths.data_root, &config.bundle_id)?;

        // 4. 打开共享 Store（失败时 lock 自动 Drop 释放，绝不启动后台 worker/热键）
        let store = Store::open(paths.store_paths(), Arc::clone(&ports.credentials))?;

        // 5. 生产交接场景：获取实例锁并成功打开 Store 后才释放移交过来的 MigrationLease
        if paths.profile.is_production() && MigrationLease::is_held(&paths.data_root) {
            MigrationLease::release_handed_off(&paths.data_root)?;
        }

        // 6. 移交 lock 与 store 进入私有 AppContext::open
        Ok(AppContext::open(paths, ports, lock, config, store))
    }
}
