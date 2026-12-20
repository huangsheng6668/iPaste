//! 原生更新器状态机与编排服务（检查 -> 下载 -> 验签 -> 安装/待重启）。

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use thiserror::Error;

use crate::download::{download_to_staging, DownloadConfig, DownloadError};
use crate::install::{InstallError, InstallerLauncher};
use crate::manifest::{evaluate_manifest, AvailableUpdate, ManifestError, UpdateChannel};
use crate::verify::{verify_staged_artifact, ArtifactVerifier, VerifiedArtifact, VerifyError};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UpdaterState {
    #[default]
    Idle,
    Checking,
    UpToDate {
        current_version: String,
    },
    Available {
        version: String,
        notes: Option<String>,
    },
    Downloading {
        version: String,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
    },
    Verifying {
        version: String,
    },
    Installing {
        version: String,
    },
    ReadyToInstall {
        version: String,
    },
    RestartPending {
        version: String,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum UpdaterError {
    #[error("{0}")]
    Manifest(#[from] ManifestError),
    #[error("{0}")]
    Download(#[from] DownloadError),
    #[error("{0}")]
    Verify(#[from] VerifyError),
    #[error("{0}")]
    Install(#[from] InstallError),
}

pub struct UpdaterService {
    channel: UpdateChannel,
    current_version: String,
    target_key: String,
    download_config: DownloadConfig,
    verifier: Arc<dyn ArtifactVerifier>,
    launcher: Arc<dyn InstallerLauncher>,
}

impl UpdaterService {
    pub fn new(
        channel: UpdateChannel,
        current_version: String,
        target_key: String,
        download_config: DownloadConfig,
        verifier: Arc<dyn ArtifactVerifier>,
        launcher: Arc<dyn InstallerLauncher>,
    ) -> Self {
        Self {
            channel,
            current_version,
            target_key,
            download_config,
            verifier,
            launcher,
        }
    }

    pub fn channel(&self) -> UpdateChannel {
        self.channel
    }

    pub fn check_manifest(&self, raw_json: &str) -> Result<Option<AvailableUpdate>, UpdaterError> {
        Ok(evaluate_manifest(
            raw_json,
            &self.current_version,
            &self.target_key,
            self.download_config.allow_http_loopback,
        )?)
    }

    pub fn download_and_verify(
        &self,
        update: &AvailableUpdate,
        staging_dir: &Path,
        cancel_flag: &AtomicBool,
    ) -> Result<VerifiedArtifact, UpdaterError> {
        let file_name = format!("ipaste-{}.pkg", update.version);
        let staged = download_to_staging(
            &update.url,
            staging_dir,
            &file_name,
            &self.download_config,
            cancel_flag,
            |_, _| {},
        )?;
        let verified = verify_staged_artifact(
            self.verifier.as_ref(),
            staged,
            &update.version,
            &update.signature,
        )?;
        Ok(verified)
    }

    pub fn install_verified(&self, artifact: &VerifiedArtifact) -> Result<(), UpdaterError> {
        self.launcher.launch(artifact)?;
        Ok(())
    }
}
