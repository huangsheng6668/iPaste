//! Task 0.4 / Foundation Task 2 Step 7 离线更新验签原型。
//!
//! 特点：
//! - 密码学验签全部委托给维护中的 `minisign-verify` crate（不手写密码学验证）；
//! - `VerifiedArtifact` 字段全部私有，只能经 `verify_artifact_reader` / `verify_artifact_bytes`
//!   全链路验证通过后构造；
//! - 严格 fail-closed 顺序：清单/产品/目标/防降级 → 流式读取（含取消检查、字节数、SHA-256、
//!   minisign 签名校验）→ 仅在验签通过后解析受全局签名保护的 `trusted_comment()` 并核对
//!   `version:` / `target:` / `product:` 绑定。

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{Cursor, Read};
use std::sync::atomic::{AtomicBool, Ordering};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use minisign_verify::{PublicKey, Signature};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// 原生更新器版本化清单（目标架构与包摘要显式绑定）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NativeUpdateManifest {
    pub product: String,
    pub version: String,
    pub targets: BTreeMap<String, NativeTargetArtifact>,
}

/// 清单中单个目标平台的更新包描述。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NativeTargetArtifact {
    pub url: String,
    pub size: u64,
    pub sha256: String,
    pub signature: String,
}

/// 验签策略入参。
#[derive(Debug, Clone, Copy)]
pub struct VerifyPolicy<'a> {
    pub pubkey_base64: &'a str,
    pub expected_product: &'a str,
    pub current_version: &'a str,
    pub expected_target: &'a str,
    /// 为 true 时只接受 prehashed minisign 签名（流式校验，原生更新器默认）。
    pub require_prehashed: bool,
}

/// 私有构造的已验签产物凭证：安装器层只接受此类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedArtifact {
    product: String,
    version: String,
    target: String,
    signed_version: String,
    size: u64,
    sha256_hex: String,
    url: String,
}

impl VerifiedArtifact {
    pub fn product(&self) -> &str {
        &self.product
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn target(&self) -> &str {
        &self.target
    }

    pub fn signed_version(&self) -> &str {
        &self.signed_version
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    pub fn sha256_hex(&self) -> &str {
        &self.sha256_hex
    }

    pub fn url(&self) -> &str {
        &self.url
    }
}

/// 更新包验签失败错误枚举（无隐式降级、无旁路）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdaterVerifyError {
    InvalidManifest,
    InvalidVersion,
    ProductMismatch,
    TargetMissing,
    DowngradeOrSameVersion,
    InvalidPublicKey,
    InvalidSignatureEncoding,
    IoError,
    Cancelled,
    SizeMismatch,
    DigestMismatch,
    SignatureVerificationFailed,
    MissingSignedVersion,
    SignedVersionMismatch,
    TargetCommentMismatch,
    ProductCommentMismatch,
}

/// 解码 minisign 公钥（兼容 Tauri 的外层 base64 包装格式与原始两行 minisign.pub 格式）。
pub fn decode_public_key(input: &str) -> Result<PublicKey, UpdaterVerifyError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(UpdaterVerifyError::InvalidPublicKey);
    }
    if trimmed.contains('\n') {
        return PublicKey::decode(trimmed).map_err(|_| UpdaterVerifyError::InvalidPublicKey);
    }
    if let Ok(decoded_bytes) = BASE64.decode(trimmed) {
        if let Ok(decoded_str) = std::str::from_utf8(&decoded_bytes) {
            if let Ok(pk) = PublicKey::decode(decoded_str) {
                return Ok(pk);
            }
        }
    }
    PublicKey::from_base64(trimmed).map_err(|_| UpdaterVerifyError::InvalidPublicKey)
}

fn decode_signature(input: &str) -> Result<Signature, UpdaterVerifyError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(UpdaterVerifyError::InvalidSignatureEncoding);
    }
    if trimmed.contains('\n') {
        return Signature::decode(trimmed)
            .map_err(|_| UpdaterVerifyError::InvalidSignatureEncoding);
    }
    let decoded_bytes = BASE64
        .decode(trimmed)
        .map_err(|_| UpdaterVerifyError::InvalidSignatureEncoding)?;
    let decoded_str = std::str::from_utf8(&decoded_bytes)
        .map_err(|_| UpdaterVerifyError::InvalidSignatureEncoding)?;
    Signature::decode(decoded_str).map_err(|_| UpdaterVerifyError::InvalidSignatureEncoding)
}

fn parse_semver(raw: &str) -> Result<Version, UpdaterVerifyError> {
    let normalized = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
    Version::parse(normalized).map_err(|_| UpdaterVerifyError::InvalidVersion)
}

fn hex_sha256(digest: &[u8]) -> String {
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn trusted_comment_field<'a>(trusted_comment: &'a str, key: &str) -> Option<&'a str> {
    let prefix = format!("{key}:");
    trusted_comment
        .split('\t')
        .find_map(|field| field.strip_prefix(&prefix))
}

/// 内存字节切片便捷入口（内部复用流式验签与取消检查）。
pub fn verify_artifact_bytes(
    policy: &VerifyPolicy<'_>,
    manifest_json: &str,
    artifact_bytes: &[u8],
) -> Result<VerifiedArtifact, UpdaterVerifyError> {
    let cancel_flag = AtomicBool::new(false);
    verify_artifact_reader(
        policy,
        manifest_json,
        Cursor::new(artifact_bytes),
        &cancel_flag,
    )
}

/// 流式校验更新清单与安装包字节流，仅全部检查通过时返回 `VerifiedArtifact`。
pub fn verify_artifact_reader<R: Read>(
    policy: &VerifyPolicy<'_>,
    manifest_json: &str,
    mut reader: R,
    cancel_flag: &AtomicBool,
) -> Result<VerifiedArtifact, UpdaterVerifyError> {
    let manifest: NativeUpdateManifest =
        serde_json::from_str(manifest_json).map_err(|_| UpdaterVerifyError::InvalidManifest)?;

    if manifest.product != policy.expected_product {
        return Err(UpdaterVerifyError::ProductMismatch);
    }

    let target_entry = manifest
        .targets
        .get(policy.expected_target)
        .ok_or(UpdaterVerifyError::TargetMissing)?;

    let current_ver = parse_semver(policy.current_version)?;
    let announced_ver = parse_semver(&manifest.version)?;
    if announced_ver <= current_ver {
        return Err(UpdaterVerifyError::DowngradeOrSameVersion);
    }

    let public_key = decode_public_key(policy.pubkey_base64)?;
    let signature = decode_signature(&target_entry.signature)?;

    let mut sha256_hasher = Sha256::new();
    let mut total_bytes: u64 = 0;
    let mut buf = [0u8; 8192];

    if policy.require_prehashed {
        let mut verifier = public_key
            .verify_stream(&signature)
            .map_err(|_| UpdaterVerifyError::SignatureVerificationFailed)?;

        loop {
            if cancel_flag.load(Ordering::SeqCst) {
                return Err(UpdaterVerifyError::Cancelled);
            }
            let n = reader
                .read(&mut buf)
                .map_err(|_| UpdaterVerifyError::IoError)?;
            if n == 0 {
                break;
            }
            if cancel_flag.load(Ordering::SeqCst) {
                return Err(UpdaterVerifyError::Cancelled);
            }
            let chunk = &buf[..n];
            total_bytes = total_bytes.saturating_add(n as u64);
            sha256_hasher.update(chunk);
            verifier.update(chunk);
        }

        if total_bytes != target_entry.size {
            return Err(UpdaterVerifyError::SizeMismatch);
        }
        let actual_sha256 = hex_sha256(&sha256_hasher.finalize());
        if actual_sha256 != target_entry.sha256.trim().to_ascii_lowercase() {
            return Err(UpdaterVerifyError::DigestMismatch);
        }

        // 先完成 minisign 密码学验签（同时验证 global signature 覆盖的 trusted comment），
        // 再读取 trusted_comment 里的任何字段。
        verifier
            .finalize()
            .map_err(|_| UpdaterVerifyError::SignatureVerificationFailed)?;

        verify_trusted_comment_bindings(
            signature.trusted_comment(),
            &announced_ver,
            policy,
            &manifest,
            target_entry,
            actual_sha256,
        )
    } else {
        let mut buffered = Vec::new();
        loop {
            if cancel_flag.load(Ordering::SeqCst) {
                return Err(UpdaterVerifyError::Cancelled);
            }
            let n = reader
                .read(&mut buf)
                .map_err(|_| UpdaterVerifyError::IoError)?;
            if n == 0 {
                break;
            }
            if cancel_flag.load(Ordering::SeqCst) {
                return Err(UpdaterVerifyError::Cancelled);
            }
            let chunk = &buf[..n];
            total_bytes = total_bytes.saturating_add(n as u64);
            sha256_hasher.update(chunk);
            buffered.extend_from_slice(chunk);
        }

        if total_bytes != target_entry.size {
            return Err(UpdaterVerifyError::SizeMismatch);
        }
        let actual_sha256 = hex_sha256(&sha256_hasher.finalize());
        if actual_sha256 != target_entry.sha256.trim().to_ascii_lowercase() {
            return Err(UpdaterVerifyError::DigestMismatch);
        }

        public_key
            .verify(&buffered, &signature, true)
            .map_err(|_| UpdaterVerifyError::SignatureVerificationFailed)?;

        verify_trusted_comment_bindings(
            signature.trusted_comment(),
            &announced_ver,
            policy,
            &manifest,
            target_entry,
            actual_sha256,
        )
    }
}

fn verify_trusted_comment_bindings(
    trusted_comment: &str,
    announced_ver: &Version,
    policy: &VerifyPolicy<'_>,
    manifest: &NativeUpdateManifest,
    target_entry: &NativeTargetArtifact,
    actual_sha256: String,
) -> Result<VerifiedArtifact, UpdaterVerifyError> {
    let signed_version_raw = trusted_comment_field(trusted_comment, "version")
        .ok_or(UpdaterVerifyError::MissingSignedVersion)?;
    let signed_ver =
        parse_semver(signed_version_raw).map_err(|_| UpdaterVerifyError::SignedVersionMismatch)?;
    if &signed_ver != announced_ver {
        return Err(UpdaterVerifyError::SignedVersionMismatch);
    }

    if let Some(signed_target) = trusted_comment_field(trusted_comment, "target") {
        if signed_target != policy.expected_target {
            return Err(UpdaterVerifyError::TargetCommentMismatch);
        }
    }

    if let Some(signed_product) = trusted_comment_field(trusted_comment, "product") {
        if signed_product != policy.expected_product {
            return Err(UpdaterVerifyError::ProductCommentMismatch);
        }
    }

    Ok(VerifiedArtifact {
        product: manifest.product.clone(),
        version: announced_ver.to_string(),
        target: policy.expected_target.to_string(),
        signed_version: signed_ver.to_string(),
        size: target_entry.size,
        sha256_hex: actual_sha256,
        url: target_entry.url.clone(),
    })
}
