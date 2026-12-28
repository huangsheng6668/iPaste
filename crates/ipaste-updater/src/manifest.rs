//! 更新清单解析、通道隔离（稳定版与独立发布通道）、三目标绑定、防降级与 HTTPS/宿主机白名单策略。

use std::collections::{BTreeMap, HashMap};

use semver::Version;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// 更新清单最大允许字节数（防止内存放大与 DoS）。
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;

/// 显式三目标架构枚举（与发布矩阵严格一一对应）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Target {
    #[serde(rename = "x86_64-pc-windows-msvc")]
    WindowsX86_64,
    #[serde(rename = "x86_64-apple-darwin")]
    MacosX86_64,
    #[serde(rename = "aarch64-apple-darwin")]
    MacosAarch64,
}

impl Target {
    pub const ALL: [Target; 3] = [
        Target::WindowsX86_64,
        Target::MacosX86_64,
        Target::MacosAarch64,
    ];

    pub fn triple(self) -> &'static str {
        match self {
            Self::WindowsX86_64 => "x86_64-pc-windows-msvc",
            Self::MacosX86_64 => "x86_64-apple-darwin",
            Self::MacosAarch64 => "aarch64-apple-darwin",
        }
    }

    /// 兼容旧 Tauri `latest.json` 的平台键名。
    pub fn legacy_key(self) -> &'static str {
        match self {
            Self::WindowsX86_64 => "windows-x86_64",
            Self::MacosX86_64 => "darwin-x86_64",
            Self::MacosAarch64 => "darwin-aarch64",
        }
    }

    pub fn min_os_floor(self) -> &'static str {
        match self {
            Self::WindowsX86_64 => "10.0.15063",
            Self::MacosX86_64 => "10.15.7",
            Self::MacosAarch64 => "11.0",
        }
    }

    pub fn parse_str(raw: &str) -> Option<Self> {
        match raw.trim() {
            "x86_64-pc-windows-msvc" | "windows-x86_64" => Some(Self::WindowsX86_64),
            "x86_64-apple-darwin" | "darwin-x86_64" => Some(Self::MacosX86_64),
            "aarch64-apple-darwin" | "darwin-aarch64" => Some(Self::MacosAarch64),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateChannel {
    /// 稳定版 GPUI 与历史客户端共用 latest.json。
    #[serde(alias = "legacy-tauri", alias = "legacy-tauri-channel")]
    Stable,
    /// 原生 GPUI 预览隔离通道。
    NativeGpuiPreview,
    /// 使用带目标三元组清单的独立发布通道。
    #[serde(rename = "native-gpui", alias = "native-gpui-channel")]
    NativeGpuiChannel,
}

impl UpdateChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::NativeGpuiPreview => "native-gpui-preview",
            Self::NativeGpuiChannel => "native-gpui",
        }
    }

    pub fn uses_target_manifest(self) -> bool {
        matches!(self, Self::NativeGpuiPreview | Self::NativeGpuiChannel)
    }

    /// 各通道独占的清单相对路径，杜绝跨通道覆写 `latest.json`。
    pub fn manifest_rel_path(self) -> &'static str {
        match self {
            Self::Stable => "latest.json",
            Self::NativeGpuiPreview => "native/preview/manifest.json",
            Self::NativeGpuiChannel => "native/latest.json",
        }
    }

    pub fn release_tag_prefix(self) -> &'static str {
        match self {
            Self::Stable => "iPaste-v",
            Self::NativeGpuiPreview => "iPaste-gpui-preview-v",
            Self::NativeGpuiChannel => "iPaste-gpui-v",
        }
    }
}

/// 产物签名与公证状态声明（每个发布记录必须显式声明）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SigningStatus {
    Signed,
    SignedAndNotarized,
    LocalTestSigned,
}

/// 原生 GPUI 更新清单中的单目标产物条目。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseAsset {
    pub url: String,
    pub size: u64,
    pub sha256: String,
    pub signature: String,
    pub min_os: String,
    pub signing_status: SigningStatus,
}

/// 原生 GPUI 强类型发布清单（产品身份、通道、semver、目标三元组、摘要与签名强绑定）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseManifest {
    pub product: String,
    pub channel: UpdateChannel,
    pub version: String,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub pub_date: Option<String>,
    pub targets: BTreeMap<Target, ReleaseAsset>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlatformAsset {
    pub url: String,
    pub signature: String,
}

/// 兼容旧 Tauri `latest.json` 清单格式。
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
    #[error("更新清单体积超限：{actual} > {limit} 字节")]
    OversizedManifest { actual: usize, limit: usize },
    #[error("更新清单 JSON 解析失败：{0}")]
    InvalidJson(String),
    #[error("更新清单字段非法：{0}")]
    InvalidField(String),
    #[error("版本号非法：{0}")]
    InvalidVersion(String),
    #[error("拒绝降级更新：当前 {current}，远端 {remote}")]
    DowngradeRejected { current: String, remote: String },
    #[error("清单缺少目标平台产物：{0}")]
    MissingPlatform(String),
    #[error("不安全的更新地址（生产环境仅允许 HTTPS 且禁止内嵌凭据）：{0}")]
    InsecureUrl(String),
    #[error("更新地址主机不在白名单中：{0}")]
    UntrustedHost(String),
}

/// 校验更新地址：生产环境强制 HTTPS，禁止 URL 内嵌 userinfo (`user:pass@`)，并按需校验主机白名单。
pub fn validate_update_url_with_hosts(
    url: &str,
    allowed_hosts: &[&str],
    allow_http_loopback: bool,
) -> Result<(), ManifestError> {
    let trimmed = url.trim();
    let rest = if let Some(r) = trimmed.strip_prefix("https://") {
        r
    } else if allow_http_loopback
        && (trimmed.starts_with("http://127.0.0.1:") || trimmed.starts_with("http://localhost:"))
    {
        trimmed.strip_prefix("http://").unwrap_or("")
    } else {
        return Err(ManifestError::InsecureUrl(trimmed.to_string()));
    };

    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return Err(ManifestError::InsecureUrl(trimmed.to_string()));
    }
    let host = authority
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if host.is_empty() {
        return Err(ManifestError::InsecureUrl(trimmed.to_string()));
    }

    if !allowed_hosts.is_empty()
        && !allowed_hosts
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(&host))
    {
        return Err(ManifestError::UntrustedHost(host));
    }
    Ok(())
}

pub fn validate_update_url(url: &str, allow_http_loopback: bool) -> Result<(), ManifestError> {
    validate_update_url_with_hosts(url, &[], allow_http_loopback)
}

pub fn parse_semver(raw: &str) -> Result<Version, ManifestError> {
    let normalized = raw.trim().trim_start_matches('v');
    Version::parse(normalized).map_err(|_| ManifestError::InvalidVersion(raw.to_string()))
}

fn is_valid_sha256_hex(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit())
}

impl ReleaseManifest {
    /// 严格解析并验证原生 GPUI 更新清单（默认生产策略：仅 HTTPS，受最大字节数限制）。
    pub fn parse(bytes: &[u8]) -> Result<Self, ManifestError> {
        Self::parse_with_policy(bytes, &[], false)
    }

    /// 带宿主机白名单与 loopback 策略解析原生 GPUI 更新清单。
    pub fn parse_with_policy(
        bytes: &[u8],
        allowed_hosts: &[&str],
        allow_http_loopback: bool,
    ) -> Result<Self, ManifestError> {
        if bytes.len() > MAX_MANIFEST_BYTES {
            return Err(ManifestError::OversizedManifest {
                actual: bytes.len(),
                limit: MAX_MANIFEST_BYTES,
            });
        }
        let manifest: Self =
            serde_json::from_slice(bytes).map_err(|e| ManifestError::InvalidJson(e.to_string()))?;

        if manifest.product.trim().is_empty() {
            return Err(ManifestError::InvalidField("product 不能为空".into()));
        }
        parse_semver(&manifest.version)?;
        if manifest.targets.is_empty() {
            return Err(ManifestError::InvalidField("targets 不能为空".into()));
        }
        for (target, asset) in &manifest.targets {
            validate_update_url_with_hosts(&asset.url, allowed_hosts, allow_http_loopback)?;
            if asset.size == 0 {
                return Err(ManifestError::InvalidField(format!(
                    "目标 {} 的 size 必须大于 0",
                    target.triple()
                )));
            }
            if !is_valid_sha256_hex(&asset.sha256) {
                return Err(ManifestError::InvalidField(format!(
                    "目标 {} 的 sha256 必须为 64 位十六进制字符串",
                    target.triple()
                )));
            }
            if asset.signature.trim().is_empty() {
                return Err(ManifestError::InvalidField(format!(
                    "目标 {} 缺少 signature",
                    target.triple()
                )));
            }
            if asset.min_os.trim().is_empty() {
                return Err(ManifestError::InvalidField(format!(
                    "目标 {} 缺少 min_os 最低系统版本声明",
                    target.triple()
                )));
            }
        }
        Ok(manifest)
    }

    pub fn asset_for(&self, target: Target) -> Result<&ReleaseAsset, ManifestError> {
        self.targets
            .get(&target)
            .ok_or_else(|| ManifestError::MissingPlatform(target.triple().to_string()))
    }
}

/// 解析并校验旧 Tauri 兼容更新清单：严格拒绝降级与非 HTTPS 生产地址；同版本返回 `Ok(None)`。
pub fn evaluate_manifest(
    raw_json: &str,
    current_version: &str,
    target_key: &str,
    allow_http_loopback: bool,
) -> Result<Option<AvailableUpdate>, ManifestError> {
    if raw_json.len() > MAX_MANIFEST_BYTES {
        return Err(ManifestError::OversizedManifest {
            actual: raw_json.len(),
            limit: MAX_MANIFEST_BYTES,
        });
    }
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
