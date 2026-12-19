//! Profile 隔离路径解析（Foundation Task 7）。
//!
//! 规则：
//! - `DataProfile::Production` 沿用现有 `com.ipaste.desktop` 平台数据根；
//! - `DataProfile::Preview` 永远解析到独立的 `com.ipaste.desktop.preview` 根与独立凭据命名空间，
//!   绝不触碰生产数据库或生产 keyring；
//! - `DataProfile::Isolated(PathBuf)` 供测试与隔离沙盒使用；
//! - 平台数据根无法解析时 fail closed 返回 `AppError::PathResolution`，绝不静默回落临时目录或新建空库。

use std::path::PathBuf;

use ipaste_core::error::AppError;
use ipaste_core::store::StorePaths;
use serde::{Deserialize, Serialize};

pub const PRODUCTION_BUNDLE_ID: &str = "com.ipaste.desktop";
pub const PREVIEW_BUNDLE_ID: &str = "com.ipaste.desktop.preview";
pub const PRODUCTION_CREDENTIAL_SERVICE: &str = "iPaste";
pub const PREVIEW_CREDENTIAL_SERVICE: &str = "iPaste-Preview";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DataProfile {
    Production,
    Preview,
    Isolated(PathBuf),
}

impl DataProfile {
    pub fn bundle_id(&self) -> &'static str {
        match self {
            DataProfile::Production => PRODUCTION_BUNDLE_ID,
            DataProfile::Preview | DataProfile::Isolated(_) => PREVIEW_BUNDLE_ID,
        }
    }

    pub fn credential_service(&self) -> &'static str {
        match self {
            DataProfile::Production => PRODUCTION_CREDENTIAL_SERVICE,
            DataProfile::Preview | DataProfile::Isolated(_) => PREVIEW_CREDENTIAL_SERVICE,
        }
    }

    pub fn is_production(&self) -> bool {
        matches!(self, DataProfile::Production)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppPaths {
    pub profile: DataProfile,
    pub data_root: PathBuf,
    pub db_path: PathBuf,
    pub image_dir: PathBuf,
    pub ocr_dir: PathBuf,
    pub backup_dir: PathBuf,
}

impl AppPaths {
    /// 按 profile 解析应用路径（纯路径计算：不创建目录、不打开或迁移数据库）。
    pub fn for_profile(profile: DataProfile) -> Result<Self, AppError> {
        Self::for_profile_with_base(profile, dirs::data_dir)
    }

    /// 可注入基础数据目录解析器的内部入口（用于单测验证目录解析失败时 fail closed）。
    pub fn for_profile_with_base(
        profile: DataProfile,
        resolve_base: impl FnOnce() -> Option<PathBuf>,
    ) -> Result<Self, AppError> {
        let data_root = match &profile {
            DataProfile::Production => {
                let base = resolve_base().ok_or_else(|| {
                    AppError::path_resolution("无法解析系统应用数据目录（拒绝静默回落空库）")
                })?;
                base.join(PRODUCTION_BUNDLE_ID)
            }
            DataProfile::Preview => {
                let base = resolve_base()
                    .ok_or_else(|| AppError::path_resolution("无法解析 Preview 应用数据目录"))?;
                base.join(PREVIEW_BUNDLE_ID)
            }
            DataProfile::Isolated(root) => {
                if root.as_os_str().is_empty() {
                    return Err(AppError::path_resolution("隔离数据根目录不能为空"));
                }
                root.clone()
            }
        };

        Ok(Self {
            profile,
            db_path: data_root.join("ipaste.sqlite3"),
            image_dir: data_root.join("clip-images"),
            ocr_dir: data_root.join("ocr"),
            backup_dir: data_root.join("migration-backups"),
            data_root,
        })
    }

    /// 适配到 `ipaste-core` 的 `StorePaths`。
    pub fn store_paths(&self) -> StorePaths {
        StorePaths::new(self.db_path.clone(), self.image_dir.clone())
    }
}
