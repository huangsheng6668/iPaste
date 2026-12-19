//! 安装器启动边界：仅接受 `VerifiedArtifact`，从类型系统上杜绝未验签文件被启动。

use std::path::PathBuf;
use std::sync::Mutex;

use thiserror::Error;

use crate::verify::VerifiedArtifact;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum InstallError {
    #[error("已验证更新包不存在")]
    ArtifactMissing,
    #[error("启动安装程序失败：{0}")]
    LaunchFailed(String),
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
