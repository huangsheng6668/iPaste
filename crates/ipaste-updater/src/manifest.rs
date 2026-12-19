//! 更新清单解析、通道隔离（Legacy Tauri vs Native GPUI）、防降级与 HTTPS 端点策略。

use std::collections::HashMap;

use semver::Version;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateChannel {
    /// 旧 Tauri 过渡线通道（绝不向未签核用户推送 GPUI 切换包）。
    LegacyTauriChannel,
    /// 原生 GPUI 预览隔离通道。
    NativeGpuiPreview,
    /// 原生 GPUI 正式通道（仅 Gate 3 放行后启用）。
    NativeGpuiChannel,
}

impl UpdateChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::LegacyTauriChannel => "legacy-tauri",
            Self::NativeGpuiPreview => "native-gpui-preview",
            Self::NativeGpuiChannel => "native-gpui",
        }
    }

    pub fn is_native_gpui(self) -> bool {
        matches!(self, Self::NativeGpuiPreview | Self::NativeGpuiChannel)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformAsset {
    pub url: String,
    pub signature: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateManifest {
    pub version: String,
    pub notes: Option<String>,
    pub pub_date: Option<String>,
    pub platforms: HashMap<String, PlatformAsset>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvailableUpdate {
    pub version: String,
    pub notes: Option<String>,
    pub url: String,
    pub signature: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ManifestError {
    #[error("更新清单 JSON 解析失败：{0}")]
    InvalidJson(String),
    #[error("版本号非法：{0}")]
    InvalidVersion(String),
    #[error("拒绝降级更新：当前 {current}，远端 {remote}")]
    DowngradeRejected { current: String, remote: String },
    #[error("清单缺少目标平台产物：{0}")]
    MissingPlatform(String),
    #[error("不安全的更新地址（生产环境仅允许 HTTPS）：{0}")]
    InsecureUrl(String),
}

pub fn validate_update_url(url: &str, allow_http_loopback: bool) -> Result<(), ManifestError> {
    let trimmed = url.trim();
    if trimmed.starts_with("https://") {
        return Ok(());
    }
    if allow_http_loopback
        && (trimmed.starts_with("http://127.0.0.1:") || trimmed.starts_with("http://localhost:"))
    {
        return Ok(());
    }
    Err(ManifestError::InsecureUrl(trimmed.to_string()))
}

pub fn parse_semver(raw: &str) -> Result<Version, ManifestError> {
    let normalized = raw.trim().trim_start_matches('v');
    Version::parse(normalized).map_err(|_| ManifestError::InvalidVersion(raw.to_string()))
}

/// 解析并校验更新清单：严格拒绝降级与非 HTTPS 生产地址；同版本返回 `Ok(None)`。
pub fn evaluate_manifest(
    raw_json: &str,
    current_version: &str,
    target_key: &str,
    allow_http_loopback: bool,
) -> Result<Option<AvailableUpdate>, ManifestError> {
    let manifest: UpdateManifest =
        serde_json::from_str(raw_json).map_err(|e| ManifestError::InvalidJson(e.to_string()))?;
    let current = parse_semver(current_version)?;
    let remote = parse_semver(&manifest.version)?;
    if remote < current {
        return Err(ManifestError::DowngradeRejected {
            current: current.to_string(),
            remote: remote.to_string(),
        });
    }
    if remote == current {
        return Ok(None);
    }
    let asset = manifest
        .platforms
        .get(target_key)
        .ok_or_else(|| ManifestError::MissingPlatform(target_key.to_string()))?;
    validate_update_url(&asset.url, allow_http_loopback)?;
    Ok(Some(AvailableUpdate {
        version: remote.to_string(),
        notes: manifest.notes,
        url: asset.url.clone(),
        signature: asset.signature.clone(),
    }))
}
