//! 系统凭据存储实现（`SystemCredentialStore`），复用现有 `iPaste` 服务名与账户映射，
//! 保留进程内读缓存并在写入/删除时失效；Preview 使用独立命名空间 `iPaste-Preview`。

use std::collections::HashMap;
use std::sync::Mutex;

use ipaste_core::credentials::{validate_device_identity_secret, CredentialSlot, CredentialStore};
use ipaste_core::error::AppError;
use keyring::Entry;

use crate::paths::{DataProfile, PREVIEW_CREDENTIAL_SERVICE, PRODUCTION_CREDENTIAL_SERVICE};

pub struct SystemCredentialStore {
    service: String,
    cache: Mutex<HashMap<String, Option<String>>>,
}

impl SystemCredentialStore {
    pub fn for_profile(profile: &DataProfile) -> Self {
        let service = match profile {
            DataProfile::Production => PRODUCTION_CREDENTIAL_SERVICE.to_string(),
            DataProfile::Preview | DataProfile::Isolated(_) => {
                PREVIEW_CREDENTIAL_SERVICE.to_string()
            }
        };
        Self::with_service(service)
    }

    pub fn with_service(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
            cache: Mutex::new(HashMap::new()),
        }
    }

    pub fn service_name(&self) -> &str {
        &self.service
    }

    fn entry_for(&self, account: &str) -> Result<Entry, AppError> {
        Entry::new(&self.service, account)
            .map_err(|e| AppError::credential(format!("无法访问系统凭据库：{e}")))
    }

    fn read_cached(&self, account: &str) -> Result<Option<String>, AppError> {
        if let Ok(guard) = self.cache.lock() {
            if let Some(hit) = guard.get(account) {
                return Ok(hit.clone());
            }
        }
        let value = match self.entry_for(account)?.get_password() {
            Ok(v) => Some(v),
            Err(keyring::Error::NoEntry) => None,
            Err(e) => return Err(AppError::credential(format!("读取系统凭据库失败：{e}"))),
        };
        if let Ok(mut guard) = self.cache.lock() {
            guard.insert(account.to_string(), value.clone());
        }
        Ok(value)
    }

    fn invalidate(&self, account: &str) {
        if let Ok(mut guard) = self.cache.lock() {
            guard.remove(account);
        }
    }
}

impl CredentialStore for SystemCredentialStore {
    fn read_api_key(&self, slot: &CredentialSlot) -> Result<Option<String>, AppError> {
        match slot {
            CredentialSlot::CloudSyncApiKey | CredentialSlot::OpenAiOcrProfileKey { .. } => {
                self.read_cached(&slot.account_name())
            }
            CredentialSlot::DeviceIdentitySecret | CredentialSlot::LegacyBigModelApiKey => Err(
                AppError::invalid_input("read_api_key 不允许访问设备身份或遗留清理槽位"),
            ),
        }
    }

    fn write_api_key(&self, slot: &CredentialSlot, value: &str) -> Result<(), AppError> {
        match slot {
            CredentialSlot::CloudSyncApiKey | CredentialSlot::OpenAiOcrProfileKey { .. } => {
                let account = slot.account_name();
                self.entry_for(&account)?
                    .set_password(value)
                    .map_err(|e| AppError::credential(format!("写入系统凭据库失败：{e}")))?;
                self.invalidate(&account);
                Ok(())
            }
            CredentialSlot::DeviceIdentitySecret | CredentialSlot::LegacyBigModelApiKey => Err(
                AppError::invalid_input("write_api_key 不允许写入设备身份或遗留清理槽位"),
            ),
        }
    }

    fn read_device_identity(&self) -> Result<Option<String>, AppError> {
        let account = CredentialSlot::DeviceIdentitySecret.account_name();
        match self.read_cached(&account)? {
            None => Ok(None),
            Some(raw) => Ok(Some(validate_device_identity_secret(&raw)?)),
        }
    }

    fn create_device_identity_if_absent(&self, new_secret_hex: &str) -> Result<String, AppError> {
        let validated_new = validate_device_identity_secret(new_secret_hex)?;
        let account = CredentialSlot::DeviceIdentitySecret.account_name();
        if let Some(existing) = self.read_cached(&account)? {
            return validate_device_identity_secret(&existing);
        }
        self.entry_for(&account)?
            .set_password(&validated_new)
            .map_err(|e| AppError::credential(format!("写入设备身份私钥失败：{e}")))?;
        self.invalidate(&account);
        Ok(validated_new)
    }

    fn delete_credential(&self, slot: &CredentialSlot) -> Result<(), AppError> {
        let account = slot.account_name();
        let result = match self.entry_for(&account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(AppError::credential(format!("删除系统凭据库条目失败：{e}"))),
        };
        self.invalidate(&account);
        result
    }
}
