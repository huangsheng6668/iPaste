//! 安装器安全边界：仅接受 `VerifiedArtifact`，提供同卷暂存、符号链接防护、旧版本保留、启动健康检查与自动回滚。
//! 绝不调用任何 shell 安装脚本。

use std::fs::{self, File};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use thiserror::Error;

use crate::manifest::Target;
use crate::verify::VerifiedArtifact;

static INSTALL_NONCE: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum InstallError {
    #[error("已验证更新包不存在")]
    ArtifactMissing,
    #[error("安装路径不安全（符号链接或路径穿越逃逸）：{0}")]
    UnsafePath(String),
    #[error("暂存更新包失败：{0}")]
    StagingFailed(String),
    #[error("磁盘空间不足，无法写入更新暂存文件")]
    DiskFull,
    #[error("替换旧版可执行文件失败（已回滚保留旧版）：{0}")]
    ReplaceFailed(String),
    #[error("新版本启动健康检查失败（已回滚恢复旧版）：{0}")]
    HealthCheckFailed(String),
    #[error("启动安装程序失败：{0}")]
    LaunchFailed(String),
}

impl InstallError {
    /// 供 UI 层展示的安全错误码（绝不包含任何路径细节或用户数据）。
    pub fn safe_code(&self) -> &'static str {
        match self {
            Self::ArtifactMissing => "update_artifact_missing",
            Self::UnsafePath(_) => "update_unsafe_path",
            Self::StagingFailed(_) => "update_staging_failed",
            Self::DiskFull => "update_disk_full",
            Self::ReplaceFailed(_) => "update_replace_failed",
            Self::HealthCheckFailed(_) => "update_health_check_failed",
            Self::LaunchFailed(_) => "update_launch_failed",
        }
    }
}

/// 分阶段安装目标配置（staging 与 install 保持同卷以支持原子替换）。
#[derive(Debug, Clone)]
pub struct InstallTarget {
    pub install_dir: PathBuf,
    pub executable_name: String,
    pub staging_dir: PathBuf,
}

impl InstallTarget {
    pub fn executable_path(&self) -> PathBuf {
        self.install_dir.join(&self.executable_name)
    }
}

/// 安装结果回执：仅记录版本、目标、旧版备份路径与回滚能力，不含任何用户数据。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallReceipt {
    pub version: String,
    pub target: Option<Target>,
    pub installed_path: PathBuf,
    pub prior_backup_path: Option<PathBuf>,
    pub rollback_available: bool,
}

/// 故障注入点（专供隔离集成测试演练中断与自动回滚）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InstallFailpoint {
    #[default]
    None,
    StageDiskFull,
    StageInterrupted,
    ReplaceInterrupted,
    RelaunchFailed,
    HealthCheckTimeout,
}

/// 新版本启动后健康检查抽象（由平台宿主实现，测试中可注入成功/超时/崩溃探针）。
pub trait HealthProbe: Send + Sync {
    fn verify_launched(&self, installed_path: &Path, expected_version: &str) -> Result<(), String>;
}

#[derive(Debug, Default)]
pub struct AlwaysHealthyProbe;

impl HealthProbe for AlwaysHealthyProbe {
    fn verify_launched(
        &self,
        installed_path: &Path,
        _expected_version: &str,
    ) -> Result<(), String> {
        if installed_path.exists() {
            Ok(())
        } else {
            Err("目标可执行文件缺失".into())
        }
    }
}

fn validate_no_symlink_or_traversal(path: &Path) -> Result<(), InstallError> {
    for comp in path.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(InstallError::UnsafePath(path.display().to_string()));
        }
    }
    let mut cur = PathBuf::new();
    for comp in path.components() {
        cur.push(comp.as_os_str());
        if let Ok(meta) = fs::symlink_metadata(&cur) {
            if meta.file_type().is_symlink() {
                return Err(InstallError::UnsafePath(cur.display().to_string()));
            }
        }
    }
    Ok(())
}

fn validate_executable_name(name: &str) -> Result<(), InstallError> {
    if name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || name == "."
    {
        return Err(InstallError::UnsafePath(name.to_string()));
    }
    Ok(())
}

/// 分阶段原生安装器：只接受 `VerifiedArtifact`，绝不调用外部 shell。
pub struct StagedInstaller;

impl StagedInstaller {
    pub fn install(
        artifact: VerifiedArtifact,
        target: &InstallTarget,
        probe: &dyn HealthProbe,
    ) -> Result<InstallReceipt, InstallError> {
        Self::install_with_failpoint(artifact, target, probe, InstallFailpoint::None)
    }

    pub fn install_with_failpoint(
        artifact: VerifiedArtifact,
        target: &InstallTarget,
        probe: &dyn HealthProbe,
        failpoint: InstallFailpoint,
    ) -> Result<InstallReceipt, InstallError> {
        if !artifact.path().exists() {
            return Err(InstallError::ArtifactMissing);
        }
        validate_executable_name(&target.executable_name)?;
        validate_no_symlink_or_traversal(&target.install_dir)?;
        validate_no_symlink_or_traversal(&target.staging_dir)?;

        fs::create_dir_all(&target.install_dir)
            .map_err(|e| InstallError::StagingFailed(e.to_string()))?;
        fs::create_dir_all(&target.staging_dir)
            .map_err(|e| InstallError::StagingFailed(e.to_string()))?;

        let installed_path = target.executable_path();
        validate_no_symlink_or_traversal(&installed_path)?;

        let payload =
            fs::read(artifact.path()).map_err(|e| InstallError::StagingFailed(e.to_string()))?;
        if payload.len() as u64 != artifact.size_bytes() {
            return Err(InstallError::StagingFailed(
                "暂存文件体积与已验证凭证不一致".into(),
            ));
        }

        let nonce = INSTALL_NONCE.fetch_add(1, Ordering::Relaxed);
        let staged_file = target
            .staging_dir
            .join(format!("{}.stage-{nonce}", target.executable_name));

        match failpoint {
            InstallFailpoint::StageDiskFull => {
                let _ = fs::remove_file(&staged_file);
                return Err(InstallError::DiskFull);
            }
            InstallFailpoint::StageInterrupted => {
                let _ = fs::write(&staged_file, &payload[..payload.len().min(4)]);
                let _ = fs::remove_file(&staged_file);
                return Err(InstallError::StagingFailed("暂存写入中途中断".into()));
            }
            _ => {}
        }

        {
            let mut f = File::create(&staged_file)
                .map_err(|e| InstallError::StagingFailed(e.to_string()))?;
            f.write_all(&payload)
                .map_err(|e| InstallError::StagingFailed(e.to_string()))?;
            f.sync_all()
                .map_err(|e| InstallError::StagingFailed(e.to_string()))?;
        }

        // 保留旧版本备份，确保任何后续失败都能完整回滚。
        let prior_backup_path = if installed_path.exists() {
            let backup = target
                .install_dir
                .join(format!("{}.prev-{nonce}.bak", target.executable_name));
            fs::copy(&installed_path, &backup)
                .map_err(|e| InstallError::ReplaceFailed(e.to_string()))?;
            Some(backup)
        } else {
            None
        };

        if failpoint == InstallFailpoint::ReplaceInterrupted {
            let _ = fs::remove_file(&staged_file);
            if let Some(ref backup) = prior_backup_path {
                let _ = fs::copy(backup, &installed_path);
            }
            return Err(InstallError::ReplaceFailed(
                "替换旧可执行文件时发生中断".into(),
            ));
        }

        // 原子提升（Windows 上目标存在时先移除再 rename，异常时立即从 backup 恢复）。
        let replace_res = promote_staged_file(&staged_file, &installed_path);
        if let Err(err) = replace_res {
            let _ = fs::remove_file(&staged_file);
            if let Some(ref backup) = prior_backup_path {
                let _ = fs::copy(backup, &installed_path);
            }
            return Err(InstallError::ReplaceFailed(err.to_string()));
        }

        // 健康检查或重启探测失败时立刻回滚恢复旧可执行文件。
        let health_res = match failpoint {
            InstallFailpoint::RelaunchFailed => Err("新版本重启启动失败".to_string()),
            InstallFailpoint::HealthCheckTimeout => Err("新版本启动健康检查超时".to_string()),
            _ => probe.verify_launched(&installed_path, artifact.version()),
        };

        if let Err(reason) = health_res {
            if let Some(ref backup) = prior_backup_path {
                let _ = fs::copy(backup, &installed_path);
            } else {
                let _ = fs::remove_file(&installed_path);
            }
            return Err(InstallError::HealthCheckFailed(reason));
        }

        Ok(InstallReceipt {
            version: artifact.version().to_string(),
            target: artifact.target(),
            installed_path,
            prior_backup_path: prior_backup_path.clone(),
            rollback_available: prior_backup_path.is_some(),
        })
    }

    /// 显式从安装回执执行回滚（用于外部启动探针触发的延迟回滚）。
    pub fn rollback(receipt: &InstallReceipt) -> Result<(), InstallError> {
        let Some(ref backup) = receipt.prior_backup_path else {
            return Err(InstallError::ReplaceFailed("无可用旧版本备份".into()));
        };
        if !backup.exists() {
            return Err(InstallError::ReplaceFailed("旧版本备份文件缺失".into()));
        }
        fs::copy(backup, &receipt.installed_path)
            .map_err(|e| InstallError::ReplaceFailed(e.to_string()))?;
        Ok(())
    }
}

fn promote_staged_file(staged_file: &Path, destination: &Path) -> std::io::Result<()> {
    if fs::rename(staged_file, destination).is_ok() {
        return Ok(());
    }
    if destination.exists() {
        fs::remove_file(destination)?;
    }
    match fs::rename(staged_file, destination) {
        Ok(()) => Ok(()),
        Err(_) => {
            fs::copy(staged_file, destination)?;
            let _ = fs::remove_file(staged_file);
            Ok(())
        }
    }
}

pub trait InstallerLauncher: Send + Sync {
    fn launch(&self, artifact: &VerifiedArtifact) -> Result<(), InstallError>;
}

/// 安全记录型启动器（供测试与预览隔离验证，不触发宿主机真实安装程序）。
#[derive(Debug, Default)]
pub struct RecordingInstallerLauncher {
    launched: Mutex<Vec<(String, PathBuf)>>,
}

impl RecordingInstallerLauncher {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn launched(&self) -> Vec<(String, PathBuf)> {
        self.launched.lock().map(|g| g.clone()).unwrap_or_default()
    }
}

impl InstallerLauncher for RecordingInstallerLauncher {
    fn launch(&self, artifact: &VerifiedArtifact) -> Result<(), InstallError> {
        if !artifact.path().exists() {
            return Err(InstallError::ArtifactMissing);
        }
        if let Ok(mut guard) = self.launched.lock() {
            guard.push((
                artifact.version().to_string(),
                artifact.path().to_path_buf(),
            ));
        }
        Ok(())
    }
}
