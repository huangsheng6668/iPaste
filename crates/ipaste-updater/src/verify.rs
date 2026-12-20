//! minisign 密码学验签与 `VerifiedArtifact` 类型能力边界（私有构造函数，未验签无法构造）。

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use minisign_verify::{PublicKey, Signature};
use semver::Version;
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::manifest::{parse_semver, ReleaseManifest, Target};

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum VerifyError {
    #[error("公钥格式非法：{0}")]
    InvalidPublicKey(String),
    #[error("签名格式非法：{0}")]
    InvalidSignature(String),
    #[error("缺少签名数据（拒绝未签名安装包）")]
    UnsignedArtifact,
    #[error("产品身份不匹配：期望 {expected}，实际 {actual}")]
    ProductMismatch { expected: String, actual: String },
    #[error("目标架构不匹配或清单缺失：{0}")]
    TargetMismatch(String),
    #[error("拒绝降级或同版本重放：当前 {current}，候选 {candidate}")]
    DowngradeRejected { current: String, candidate: String },
    #[error("更新包大小不匹配：期望 {expected}，实际 {actual}")]
    SizeMismatch { expected: u64, actual: u64 },
    #[error("更新包 SHA-256 摘要不匹配")]
    DigestMismatch,
    #[error("签名 trusted comment 缺少 version:<semver> 绑定")]
    MissingSignedVersion,
    #[error("签名版本不匹配：期望 {expected}，签名声称 {signed}")]
    VersionMismatch { expected: String, signed: String },
    #[error("签名目标绑定不匹配：期望 {expected}，签名声称 {signed}")]
    TargetCommentMismatch { expected: String, signed: String },
    #[error("签名产品绑定不匹配：期望 {expected}，签名声称 {signed}")]
    ProductCommentMismatch { expected: String, signed: String },
    #[error("minisign 密码学验签失败：{0}")]
    SignatureMismatch(String),
    #[error("验签已取消")]
    Cancelled,
    #[error("读取暂存更新包失败：{0}")]
    Io(String),
}

/// 仅在通过签名、摘要、目标架构与 `version:` 绑定校验后方可构造的已验证产物凭证。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedArtifact {
    path: PathBuf,
    product: String,
    version: String,
    target: Option<Target>,
    size_bytes: u64,
    sha256_hex: String,
}

impl VerifiedArtifact {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn product(&self) -> &str {
        &self.product
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn target(&self) -> Option<Target> {
        self.target
    }

    pub fn size_bytes(&self) -> u64 {
        self.size_bytes
    }

    pub fn sha256_hex(&self) -> &str {
        &self.sha256_hex
    }
}

/// 解码 minisign 公钥（兼容 Tauri 外层 base64 包装格式、两行 `minisign.pub` 文本与裸 base64 公钥）。
pub fn decode_public_key(input: &str) -> Result<PublicKey, VerifyError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(VerifyError::InvalidPublicKey("公钥为空".into()));
    }
    if trimmed.contains('\n') {
        return PublicKey::decode(trimmed)
            .map_err(|e| VerifyError::InvalidPublicKey(e.to_string()));
    }
    if let Ok(decoded_bytes) = BASE64.decode(trimmed) {
        if let Ok(decoded_str) = std::str::from_utf8(&decoded_bytes) {
            if let Ok(pk) = PublicKey::decode(decoded_str) {
                return Ok(pk);
            }
        }
    }
    PublicKey::from_base64(trimmed).map_err(|e| VerifyError::InvalidPublicKey(e.to_string()))
}

/// 解码 minisign 签名（兼容原始四行签名与 Tauri 外层 base64 包装格式）。
pub fn decode_signature(input: &str) -> Result<Signature, VerifyError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(VerifyError::UnsignedArtifact);
    }
    if trimmed.contains('\n') {
        return Signature::decode(trimmed)
            .map_err(|e| VerifyError::InvalidSignature(e.to_string()));
    }
    let decoded_bytes = BASE64
        .decode(trimmed)
        .map_err(|e| VerifyError::InvalidSignature(e.to_string()))?;
    let decoded_str = std::str::from_utf8(&decoded_bytes)
        .map_err(|e| VerifyError::InvalidSignature(e.to_string()))?;
    Signature::decode(decoded_str).map_err(|e| VerifyError::InvalidSignature(e.to_string()))
}

/// 从 minisign trusted comment 提取 `<key>:<value>` 字段。
pub fn extract_trusted_comment_field<'a>(trusted_comment: &'a str, key: &str) -> Option<&'a str> {
    let prefix = format!("{key}:");
    trusted_comment
        .split_whitespace()
        .find_map(|token| token.strip_prefix(&prefix))
        .filter(|v| !v.is_empty())
}

/// 从 minisign trusted comment 提取 `version:<semver>` 字段。
pub fn extract_signed_version(trusted_comment: &str) -> Option<&str> {
    extract_trusted_comment_field(trusted_comment, "version")
}

fn hex_sha256(digest: &[u8]) -> String {
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

/// 校验原生 GPUI 更新包文件与 minisign 签名（严格 fail-closed 顺序）：
/// 1. 产品、目标架构、防降级校验；
/// 2. 公钥与签名解码；
/// 3. 流式读取并同步校验取消标志、精确字节数、SHA-256 摘要与 minisign 密码学签名；
/// 4. 验签通过后再核对受全局签名保护的 `trusted_comment()` 中 `version:` / `target:` / `product:` 字段；
/// 5. 全部通过后方签发 `VerifiedArtifact`。
#[allow(clippy::too_many_arguments)]
pub fn verify_artifact(
    artifact: &Path,
    signature_override: Option<&str>,
    manifest: &ReleaseManifest,
    target: Target,
    current_version: &Version,
    public_key_b64: &str,
    expected_product: &str,
    cancel_flag: &AtomicBool,
) -> Result<VerifiedArtifact, VerifyError> {
    if manifest.product != expected_product {
        return Err(VerifyError::ProductMismatch {
            expected: expected_product.to_string(),
            actual: manifest.product.clone(),
        });
    }

    let asset = manifest
        .targets
        .get(&target)
        .ok_or_else(|| VerifyError::TargetMismatch(target.triple().to_string()))?;

    let announced_ver =
        parse_semver(&manifest.version).map_err(|_| VerifyError::VersionMismatch {
            expected: manifest.version.clone(),
            signed: String::new(),
        })?;
    if announced_ver <= *current_version {
        return Err(VerifyError::DowngradeRejected {
            current: current_version.to_string(),
            candidate: announced_ver.to_string(),
        });
    }

    let sig_raw = signature_override.unwrap_or(&asset.signature);
    let pk = decode_public_key(public_key_b64)?;
    let sig = decode_signature(sig_raw)?;

    let mut file = File::open(artifact).map_err(|e| VerifyError::Io(e.to_string()))?;
    let mut verifier = pk
        .verify_stream(&sig)
        .map_err(|e| VerifyError::SignatureMismatch(e.to_string()))?;
    let mut sha256_hasher = Sha256::new();
    let mut total_bytes: u64 = 0;
    let mut buf = [0u8; 16 * 1024];

    loop {
        if cancel_flag.load(Ordering::SeqCst) {
            return Err(VerifyError::Cancelled);
        }
        let n = file
            .read(&mut buf)
            .map_err(|e| VerifyError::Io(e.to_string()))?;
        if n == 0 {
            break;
        }
        if cancel_flag.load(Ordering::SeqCst) {
            return Err(VerifyError::Cancelled);
        }
        let chunk = &buf[..n];
        total_bytes = total_bytes.saturating_add(n as u64);
        if total_bytes > asset.size {
            return Err(VerifyError::SizeMismatch {
                expected: asset.size,
                actual: total_bytes,
            });
        }
        sha256_hasher.update(chunk);
        verifier.update(chunk);
    }

    if total_bytes != asset.size {
        return Err(VerifyError::SizeMismatch {
            expected: asset.size,
            actual: total_bytes,
        });
    }

    let actual_sha256 = hex_sha256(&sha256_hasher.finalize());
    if actual_sha256 != asset.sha256.trim().to_ascii_lowercase() {
        return Err(VerifyError::DigestMismatch);
    }

    verifier
        .finalize()
        .map_err(|e| VerifyError::SignatureMismatch(e.to_string()))?;

    let trusted = sig.trusted_comment();
    let signed_raw = extract_signed_version(trusted).ok_or(VerifyError::MissingSignedVersion)?;
    let signed_ver = parse_semver(signed_raw).map_err(|_| VerifyError::VersionMismatch {
        expected: announced_ver.to_string(),
        signed: signed_raw.to_string(),
    })?;
    if signed_ver != announced_ver {
        return Err(VerifyError::VersionMismatch {
            expected: announced_ver.to_string(),
            signed: signed_ver.to_string(),
        });
    }

    if let Some(signed_target) = extract_trusted_comment_field(trusted, "target") {
        if signed_target != target.triple() && signed_target != target.legacy_key() {
            return Err(VerifyError::TargetCommentMismatch {
                expected: target.triple().to_string(),
                signed: signed_target.to_string(),
            });
        }
    }

    if let Some(signed_product) = extract_trusted_comment_field(trusted, "product") {
        if signed_product != expected_product {
            return Err(VerifyError::ProductCommentMismatch {
                expected: expected_product.to_string(),
                signed: signed_product.to_string(),
            });
        }
    }

    Ok(VerifiedArtifact {
        path: artifact.to_path_buf(),
        product: manifest.product.clone(),
        version: announced_ver.to_string(),
        target: Some(target),
        size_bytes: total_bytes,
        sha256_hex: actual_sha256,
    })
}

/// 校验更新包字节与 minisign 签名（先密码学验签，再校验 trusted comment 中的 version 绑定）。
/// 兼容旧 Tauri 签名格式（允许 non-prehashed 与 prehashed）。
pub fn verify_signed_bytes(
    public_key_b64: &str,
    expected_version: &str,
    artifact_bytes: &[u8],
    signature_text: &str,
) -> Result<String, VerifyError> {
    let pk = decode_public_key(public_key_b64)?;
    let sig = decode_signature(signature_text)?;

    pk.verify(artifact_bytes, &sig, true)
        .map_err(|e| VerifyError::SignatureMismatch(e.to_string()))?;

    let signed_raw =
        extract_signed_version(sig.trusted_comment()).ok_or(VerifyError::MissingSignedVersion)?;
    let expected_norm = expected_version.trim().trim_start_matches('v');
    let signed_norm = signed_raw.trim().trim_start_matches('v');
    if expected_norm != signed_norm {
        return Err(VerifyError::VersionMismatch {
            expected: expected_norm.to_string(),
            signed: signed_norm.to_string(),
        });
    }
    Ok(signed_norm.to_string())
}

pub trait ArtifactVerifier: Send + Sync {
    fn verify(
        &self,
        expected_version: &str,
        artifact_bytes: &[u8],
        signature_text: &str,
    ) -> Result<String, VerifyError>;
}

pub struct MinisignVerifier {
    public_key_b64: String,
}

impl MinisignVerifier {
    pub fn new(public_key_b64: String) -> Self {
        Self { public_key_b64 }
    }
}

impl ArtifactVerifier for MinisignVerifier {
    fn verify(
        &self,
        expected_version: &str,
        artifact_bytes: &[u8],
        signature_text: &str,
    ) -> Result<String, VerifyError> {
        verify_signed_bytes(
            &self.public_key_b64,
            expected_version,
            artifact_bytes,
            signature_text,
        )
    }
}

/// 校验磁盘暂存文件并签发 `VerifiedArtifact`；校验失败时立即删除暂存文件。
pub fn verify_staged_artifact(
    verifier: &dyn ArtifactVerifier,
    staged_path: PathBuf,
    expected_version: &str,
    signature_text: &str,
) -> Result<VerifiedArtifact, VerifyError> {
    let bytes = fs::read(&staged_path).map_err(|e| VerifyError::Io(e.to_string()))?;
    match verifier.verify(expected_version, &bytes, signature_text) {
        Ok(verified_version) => {
            let digest = hex_sha256(&Sha256::digest(&bytes));
            Ok(VerifiedArtifact {
                path: staged_path,
                product: "iPaste".to_string(),
                version: verified_version,
                target: None,
                size_bytes: bytes.len() as u64,
                sha256_hex: digest,
            })
        }
        Err(err) => {
            let _ = fs::remove_file(&staged_path);
            Err(err)
        }
    }
}
