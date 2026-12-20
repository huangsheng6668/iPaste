//! 设备持久化身份（依赖 CredentialStore 窄接口，损坏时 fail closed，绝不静默重生）。

use std::fmt;
use std::sync::Arc;

use ipaste_core::credentials::CredentialStore;
use sha2::{Digest, Sha256};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum IdentityError {
    #[error("设备身份私钥格式损坏，已阻止同步（不会自动覆盖旧身份）")]
    CorruptIdentity,
    #[error("凭据库访问失败：{0}")]
    Store(String),
}

pub struct DeviceIdentity {
    node_id: String,
    #[allow(dead_code)]
    secret_hex: String,
}

impl fmt::Debug for DeviceIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceIdentity")
            .field("node_id", &self.node_id)
            .field("secret_hex", &"<redacted>")
            .finish()
    }
}

impl DeviceIdentity {
    pub fn load_or_create(credentials: &Arc<dyn CredentialStore>) -> Result<Self, IdentityError> {
        match credentials.read_device_identity() {
            Ok(Some(secret_hex)) => Ok(Self::from_secret(secret_hex)),
            Ok(None) => {
                let candidate = format!(
                    "{:032x}{:032x}",
                    Uuid::new_v4().as_u128(),
                    Uuid::new_v4().as_u128()
                );
                let persisted = credentials
                    .create_device_identity_if_absent(&candidate)
                    .map_err(map_credential_error)?;
                Ok(Self::from_secret(persisted))
            }
            Err(err) => Err(map_credential_error(err)),
        }
    }

    pub fn node_id(&self) -> &str {
        &self.node_id
    }

    fn from_secret(secret_hex: String) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(b"ipaste-lan-node-v6:");
        hasher.update(secret_hex.as_bytes());
        let digest = hasher.finalize();
        let mut node_id = String::with_capacity(32);
        for byte in &digest[..16] {
            use std::fmt::Write as _;
            let _ = write!(&mut node_id, "{byte:02x}");
        }
        Self {
            node_id,
            secret_hex,
        }
    }
}

fn map_credential_error(err: ipaste_core::error::AppError) -> IdentityError {
    let msg = err.to_string();
    if msg.contains("格式损坏") {
        IdentityError::CorruptIdentity
    } else {
        IdentityError::Store(msg)
    }
}
