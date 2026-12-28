//! OCR 模型清单结构与严格校验（版本、平台目标、相对路径、大小与 SHA-256）。

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::paths::validate_relative_path;

pub const KNOWN_MODEL_TARGETS: &[&str] = &["windows-x86_64", "macos-aarch64"];

#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(tag = "code", content = "detail", rename_all = "snake_case")]
pub enum InstallError {
    #[error("已取消模型下载")]
    Cancelled,
    #[error("模型清单路径不安全：{0}")]
    UnsafePath(String),
    #[error("模型清单目标平台不受支持：{0}")]
    UnknownTarget(String),
    #[error("模型清单下载地址必须使用 HTTPS")]
    InsecureUrl,
    #[error("模型清单为空")]
    EmptyManifest,
    #[error("模型文件禁止使用压缩包：{0}")]
    ArchiveDisallowed(String),
    #[error("模型文件大小不匹配（期望 {expected}，实际 {actual}）")]
    SizeMismatch { expected: u64, actual: u64 },
    #[error("模型文件 SHA-256 校验失败：{0}")]
    Sha256Mismatch(String),
    #[error("模型下载中断：{0}")]
    DownloadFailed(String),
    #[error("文件系统错误：{0}")]
    Io(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelManifestFile {
    pub name: String,
    pub relative_path: String,
    pub role: String,
    pub size: u64,
    pub sha256: String,
    #[serde(default)]
    pub archive: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelManifest {
    pub engine: String,
    pub version: String,
    pub target: String,
    pub base_url: String,
    pub files: Vec<ModelManifestFile>,
}

pub fn validate_model_manifest(
    manifest: &ModelManifest,
    expected_target: &str,
) -> Result<(), InstallError> {
    if !KNOWN_MODEL_TARGETS.contains(&manifest.target.as_str())
        || manifest.target != expected_target
    {
        return Err(InstallError::UnknownTarget(manifest.target.clone()));
    }
    if !manifest.base_url.trim().starts_with("https://") {
        return Err(InstallError::InsecureUrl);
    }
    if manifest.files.is_empty() {
        return Err(InstallError::EmptyManifest);
    }
    for file in &manifest.files {
        if file.name.contains('/') || file.name.contains('\\') || file.name.contains("..") {
            return Err(InstallError::UnsafePath(file.name.clone()));
        }
        validate_relative_path(&file.relative_path)?;
        if file.archive.is_some() {
            return Err(InstallError::ArchiveDisallowed(file.name.clone()));
        }
        if file.size == 0 {
            return Err(InstallError::SizeMismatch {
                expected: 1,
                actual: 0,
            });
        }
        let valid_hex =
            file.sha256.len() == 64 && file.sha256.bytes().all(|b| b.is_ascii_hexdigit());
        if !valid_hex {
            return Err(InstallError::Sha256Mismatch(file.name.clone()));
        }
    }
    Ok(())
}
