//! 凭据槽位与窄凭据接口契约（无 OS/keyring 依赖）。
//!
//! 设计约束（Foundation 契约）：
//! - UI 层永不获得 `CredentialStore` 句柄或明文密钥；
//! - 方法按用途细分（`read_api_key` / `write_api_key` / `read_device_identity` /
//!   `create_device_identity_if_absent` / `delete_credential`），禁止通用无限制读写；
//! - 已持久化的设备身份若格式损坏，必须 fail closed 返回错误，严禁静默重新生成。

use std::collections::HashMap;
use std::sync::Mutex;

use crate::error::AppError;

pub const LEGACY_OPENAI_OCR_PROFILE_ID: &str = "legacy";

/// 受类型约束的凭据槽位。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CredentialSlot {
    CloudSyncApiKey,
    DeviceIdentitySecret,
    OpenAiOcrProfileKey { profile_id: String },
    LegacyBigModelApiKey,
}

impl CredentialSlot {
    /// 映射到系统凭据库账户名（与 v1.12.1 现有账户名完全一致）。
    pub fn account_name(&self) -> String {
        match self {
            CredentialSlot::CloudSyncApiKey => "cloud_api_key".to_string(),
            CredentialSlot::DeviceIdentitySecret => "device_sync_secret".to_string(),
            CredentialSlot::OpenAiOcrProfileKey { profile_id } => {
                if profile_id == LEGACY_OPENAI_OCR_PROFILE_ID {
                    "openai_ocr_api_key".to_string()
                } else {
                    format!("openai_ocr_api_key:{profile_id}")
                }
            }
            CredentialSlot::LegacyBigModelApiKey => "bigmodel_api_key".to_string(),
        }
    }
}

/// 校验持久化设备身份私钥格式（64 位十六进制，32 字节 Ed25519 种子）。
pub fn validate_device_identity_secret(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(AppError::credential(
            "已保存的设备身份私钥格式损坏，已阻止同步（不会自动覆盖旧身份）",
        ));
    }
    Ok(trimmed.to_ascii_lowercase())
}

/// 按用途细分的凭据存储契约。
pub trait CredentialStore: Send + Sync {
    /// 读取 API Key（仅允许 `CloudSyncApiKey` 与 `OpenAiOcrProfileKey`）。
    fn read_api_key(&self, slot: &CredentialSlot) -> Result<Option<String>, AppError>;

    /// 写入 API Key（仅允许 `CloudSyncApiKey` 与 `OpenAiOcrProfileKey`）。
    fn write_api_key(&self, slot: &CredentialSlot, value: &str) -> Result<(), AppError>;

    /// 读取设备身份私钥；若存在但格式损坏则 fail closed 报错。
    fn read_device_identity(&self) -> Result<Option<String>, AppError>;

    /// 仅当设备身份不存在时写入新身份；若已存在且有效则返回既有值，若已存在但损坏则报错。
    fn create_device_identity_if_absent(&self, new_secret_hex: &str) -> Result<String, AppError>;

    /// 幂等删除任意槽位（条目不存在视为成功）。
    fn delete_credential(&self, slot: &CredentialSlot) -> Result<(), AppError>;
}

/// 进程内隔离内存凭据存储（测试与 Preview 隔离环境用；绝不触碰系统凭据管理器）。
#[derive(Debug, Default)]
pub struct InMemoryCredentialStore {
    entries: Mutex<HashMap<String, String>>,
    force_error: Mutex<Option<String>>,
}

impl InMemoryCredentialStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// 仅测试用：注入凭据库故障（验证 fail-closed 与容错路径）。
    pub fn set_forced_error(&self, message: Option<String>) {
        if let Ok(mut guard) = self.force_error.lock() {
            *guard = message;
        }
    }

    /// 仅测试用：直接写入原始字符串（含损坏的设备身份），用于验证 fail-closed。
    pub fn insert_raw_for_test(&self, slot: &CredentialSlot, raw: &str) {
        if let Ok(mut guard) = self.entries.lock() {
            guard.insert(slot.account_name(), raw.to_string());
        }
    }

    fn check_error(&self) -> Result<(), AppError> {
        if let Ok(guard) = self.force_error.lock() {
            if let Some(msg) = guard.as_ref() {
                return Err(AppError::credential(msg.clone()));
            }
        }
        Ok(())
    }
}

impl CredentialStore for InMemoryCredentialStore {
    fn read_api_key(&self, slot: &CredentialSlot) -> Result<Option<String>, AppError> {
        self.check_error()?;
        match slot {
            CredentialSlot::CloudSyncApiKey | CredentialSlot::OpenAiOcrProfileKey { .. } => {
                let guard = self
                    .entries
                    .lock()
                    .map_err(|_| AppError::credential("内存凭据库锁中毒"))?;
                Ok(guard.get(&slot.account_name()).cloned())
            }
            CredentialSlot::DeviceIdentitySecret | CredentialSlot::LegacyBigModelApiKey => Err(
                AppError::invalid_input("read_api_key 不允许访问设备身份或遗留清理槽位"),
            ),
        }
    }

    fn write_api_key(&self, slot: &CredentialSlot, value: &str) -> Result<(), AppError> {
        self.check_error()?;
        match slot {
            CredentialSlot::CloudSyncApiKey | CredentialSlot::OpenAiOcrProfileKey { .. } => {
                let mut guard = self
                    .entries
                    .lock()
                    .map_err(|_| AppError::credential("内存凭据库锁中毒"))?;
                guard.insert(slot.account_name(), value.to_string());
                Ok(())
            }
            CredentialSlot::DeviceIdentitySecret | CredentialSlot::LegacyBigModelApiKey => Err(
                AppError::invalid_input("write_api_key 不允许写入设备身份或遗留清理槽位"),
            ),
        }
    }

    fn read_device_identity(&self) -> Result<Option<String>, AppError> {
        self.check_error()?;
        let guard = self
            .entries
            .lock()
            .map_err(|_| AppError::credential("内存凭据库锁中毒"))?;
        match guard.get(&CredentialSlot::DeviceIdentitySecret.account_name()) {
            None => Ok(None),
            Some(raw) => Ok(Some(validate_device_identity_secret(raw)?)),
        }
    }

    fn create_device_identity_if_absent(&self, new_secret_hex: &str) -> Result<String, AppError> {
        self.check_error()?;
        let validated_new = validate_device_identity_secret(new_secret_hex)?;
        let mut guard = self
            .entries
            .lock()
            .map_err(|_| AppError::credential("内存凭据库锁中毒"))?;
        let key = CredentialSlot::DeviceIdentitySecret.account_name();
        if let Some(existing) = guard.get(&key) {
            return validate_device_identity_secret(existing);
        }
        guard.insert(key, validated_new.clone());
        Ok(validated_new)
    }

    fn delete_credential(&self, slot: &CredentialSlot) -> Result<(), AppError> {
        self.check_error()?;
        let mut guard = self
            .entries
            .lock()
            .map_err(|_| AppError::credential("内存凭据库锁中毒"))?;
        guard.remove(&slot.account_name());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_account_mapping_preserves_legacy_names() {
        assert_eq!(
            CredentialSlot::CloudSyncApiKey.account_name(),
            "cloud_api_key"
        );
        assert_eq!(
            CredentialSlot::DeviceIdentitySecret.account_name(),
            "device_sync_secret"
        );
        assert_eq!(
            CredentialSlot::OpenAiOcrProfileKey {
                profile_id: LEGACY_OPENAI_OCR_PROFILE_ID.to_string()
            }
            .account_name(),
            "openai_ocr_api_key"
        );
        assert_eq!(
            CredentialSlot::OpenAiOcrProfileKey {
                profile_id: "p1".to_string()
            }
            .account_name(),
            "openai_ocr_api_key:p1"
        );
        assert_eq!(
            CredentialSlot::LegacyBigModelApiKey.account_name(),
            "bigmodel_api_key"
        );
    }

    #[test]
    fn corrupt_device_identity_fails_closed_and_never_overwrites() {
        let store = InMemoryCredentialStore::new();
        store.insert_raw_for_test(&CredentialSlot::DeviceIdentitySecret, "corrupted-not-hex");

        let read_err = store.read_device_identity().unwrap_err();
        assert_eq!(read_err.code(), "credential_error");

        let valid_new = "a".repeat(64);
        let create_err = store
            .create_device_identity_if_absent(&valid_new)
            .unwrap_err();
        assert_eq!(create_err.code(), "credential_error");
    }

    #[test]
    fn api_key_methods_reject_device_identity_and_legacy_slots() {
        let store = InMemoryCredentialStore::new();
        assert_eq!(
            store
                .read_api_key(&CredentialSlot::DeviceIdentitySecret)
                .unwrap_err()
                .code(),
            "invalid_input"
        );
        assert_eq!(
            store
                .write_api_key(&CredentialSlot::LegacyBigModelApiKey, "x")
                .unwrap_err()
                .code(),
            "invalid_input"
        );
    }
}
