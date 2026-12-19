//! 跨版本迁移租约（`MigrationLease`）、按身份隔离的单实例锁（`SingleInstanceLock`）
//! 以及只读旧进程探测守卫（`LegacyProcessGuard`）。
//!
//! 锁定边界（Foundation Task 7）：
//! - `MigrationLease`：位于用户数据根的确定性原子锁文件 `.ipaste-migration.lease`，
//!   用于串行化「更新器/安装器 → 过渡桥退出 → 一致性备份 → 新 GPUI 接管」；
//! - `SingleInstanceLock`：按 `(data_root, product_identity)` 作用域隔离的原子锁文件，
//!   同一身份只允许一个实例运行；Preview 与 Production 互不干扰；
//! - `LegacyProcessGuard`：只读探测已安装旧版进程是否仍在运行，绝不强杀进程；
//!   若检测到运行中则 fail closed 阻止 Store 打开与后台服务启动。

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use ipaste_core::error::AppError;

/// 跨版本迁移租约：Drop 时自动释放锁文件（也可通过 `handoff_without_release` 移交给新进程）。
#[derive(Debug)]
pub struct MigrationLease {
    path: PathBuf,
    _file: File,
    released: bool,
}

impl MigrationLease {
    pub fn lease_path(user_data_root: &Path) -> PathBuf {
        user_data_root.join(".ipaste-migration.lease")
    }

    pub fn acquire(user_data_root: &Path, holder_label: &str) -> Result<Self, AppError> {
        fs::create_dir_all(user_data_root)
            .map_err(|e| AppError::path_resolution(format!("无法创建租约目录：{e}")))?;
        let path = Self::lease_path(user_data_root);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|_| {
                AppError::migration_lease_busy(format!(
                    "跨版本迁移租约已被占用：{}",
                    path.display()
                ))
            })?;
        let _ = writeln!(file, "pid={}\nholder={holder_label}", std::process::id());
        let _ = file.sync_all();
        Ok(Self {
            path,
            _file: file,
            released: false,
        })
    }

    /// 检查当前是否存在未释放的迁移租约。
    pub fn is_held(user_data_root: &Path) -> bool {
        Self::lease_path(user_data_root).exists()
    }

    /// 过渡桥在退出前把租约留给安装器/新 GPUI 进程：Drop 时不删除锁文件。
    pub fn handoff_to_successor(mut self) -> PathBuf {
        self.released = true;
        self.path.clone()
    }

    /// 新 GPUI 在成功拿到 `SingleInstanceLock` 并打开 `Store` 后显式释放移交过来的租约。
    pub fn release_handed_off(user_data_root: &Path) -> Result<(), AppError> {
        let path = Self::lease_path(user_data_root);
        if path.exists() {
            fs::remove_file(&path)
                .map_err(|e| AppError::store(format!("释放迁移租约失败：{e}")))?;
        }
        Ok(())
    }
}

impl Drop for MigrationLease {
    fn drop(&mut self) {
        if !self.released {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// 按 `(data_root, product_identity)` 作用域隔离的单实例锁。
#[derive(Debug)]
pub struct SingleInstanceLock {
    path: PathBuf,
    identity: String,
    _file: File,
}

impl SingleInstanceLock {
    pub fn lock_path(data_root: &Path, product_identity: &str) -> PathBuf {
        let safe_id: String = product_identity
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '.' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        data_root.join(format!(".instance-{safe_id}.lock"))
    }

    pub fn acquire(data_root: &Path, product_identity: &str) -> Result<Self, AppError> {
        fs::create_dir_all(data_root)
            .map_err(|e| AppError::path_resolution(format!("无法创建实例锁目录：{e}")))?;
        let path = Self::lock_path(data_root, product_identity);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|_| {
                AppError::instance_lock_busy(format!(
                    "同一产品身份（{product_identity}）已有实例正在运行：{}",
                    path.display()
                ))
            })?;
        let _ = writeln!(
            file,
            "pid={}\nidentity={product_identity}",
            std::process::id()
        );
        let _ = file.sync_all();
        Ok(Self {
            path,
            identity: product_identity.to_string(),
            _file: file,
        })
    }

    pub fn identity(&self) -> &str {
        &self.identity
    }
}

impl Drop for SingleInstanceLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// 只读探测旧版已安装 Tauri 进程是否仍在运行。
pub trait LegacyProcessProbe: Send + Sync {
    fn is_legacy_process_running(
        &self,
        data_root: &Path,
        legacy_identity: &str,
    ) -> Result<bool, AppError>;
}

/// 默认只读探测实现：仅检查数据根下的旧版运行态标记（不强杀、不侵入用户桌面进程）。
#[derive(Debug, Default)]
pub struct DefaultLegacyProcessProbe;

impl LegacyProcessProbe for DefaultLegacyProcessProbe {
    fn is_legacy_process_running(
        &self,
        data_root: &Path,
        legacy_identity: &str,
    ) -> Result<bool, AppError> {
        let marker = SingleInstanceLock::lock_path(data_root, legacy_identity);
        Ok(marker.exists())
    }
}

pub struct LegacyProcessGuard;

impl LegacyProcessGuard {
    pub fn ensure_not_running(
        probe: &dyn LegacyProcessProbe,
        data_root: &Path,
        legacy_identity: &str,
    ) -> Result<(), AppError> {
        if probe.is_legacy_process_running(data_root, legacy_identity)? {
            return Err(AppError::legacy_process_running(format!(
                "检测到旧版 iPaste（{legacy_identity}）仍在运行，请先完全退出旧版后再启动"
            )));
        }
        Ok(())
    }
}
