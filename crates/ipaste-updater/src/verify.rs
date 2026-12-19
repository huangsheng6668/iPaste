//! minisign 密码学验签与 `VerifiedArtifact` 类型能力边界（私有构造函数，未验签无法构造）。

use std::fs;
use std::path::{Path, PathBuf};

use minisign_verify::{PublicKey, Signature};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum VerifyError {
    #[error("公钥格式非法：{0}")]
    InvalidPublicKey(String),
    #[error("签名格式非法：{0}")]
    InvalidSignature(String),
    #[error("签名 trusted comment 缺少 version:<semver> 绑定")]
    MissingSignedVersion,
    #[error("签名版本不匹配：期望 {expected}，签名声称 {signed}")]
    VersionMismatch { expected: String, signed: String },
    #[error("minisign 密码学验签失败：{0}")]
    SignatureMismatch(String),
    #[error("读取暂存更新包失败：{0}")]
    Io(String),
}

/// 仅在通过签名与 `version:` 绑定校验后方可构造的已验证产物凭证。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedArtifact {
    path: PathBuf,
    version: String,
    size_bytes: u64,
}

impl VerifiedArtifact {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn size_bytes(&self) -> u64 {
        self.size_bytes
    }
}

/// 从 minisign trusted comment 提取 `version:<semver>` 字段。
pub fn extract_signed_version(trusted_comment: &str) -> Option<&str> {
    trusted_comment
        .split_whitespace()
        .find_map(|token| token.strip_prefix("version:"))
        .filter(|v| !v.is_empty())
}

/// 校验更新包字节与 minisign 签名（先密码学验签，再校验 trusted comment 中的 version 绑定）。
pub fn verify_signed_bytes(
    public_key_b64: &str,
    expected_version: &str,
    artifact_bytes: &[u8],
    signature_text: &str,
) -> Result<String, VerifyError> {
    let pk = PublicKey::from_base64(public_key_b64)
        .map_err(|e| VerifyError::InvalidPublicKey(e.to_string()))?;
    let sig = Signature::decode(signature_text)
        .map_err(|e| VerifyError::InvalidSignature(e.to_string()))?;

    pk.verify(artifact_bytes, &sig, false)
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
        Ok(verified_version) => Ok(VerifiedArtifact {
            path: staged_path,
            version: verified_version,
            size_bytes: bytes.len() as u64,
        }),
        Err(err) => {
            let _ = fs::remove_file(&staged_path);
            Err(err)
        }
    }
}
