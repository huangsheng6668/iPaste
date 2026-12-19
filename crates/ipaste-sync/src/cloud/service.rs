//! 自托管云同步服务：严格白名单（仅已保存分类 + 文本/链接/颜色/HTML 条目 + tombstones），
//! 绝不同步自动剪贴板历史、图片或文件；API Key 仅在请求时从 `CredentialStore` 读取。

use std::sync::Arc;
use std::time::Duration;

use ipaste_core::credentials::{CredentialSlot, CredentialStore};
use ipaste_core::model::{Category, CategoryItem, CloudPushPayload, Tombstone};
use ipaste_core::sync_policy::build_filtered_cloud_payload;

use crate::cloud::client::{CloudHttpClient, CloudSyncError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyUpdate {
    KeepExisting,
    Replace(String),
    Clear,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudSyncSettingsView {
    pub api_address: String,
    pub enabled: bool,
    pub has_api_key: bool,
}

pub struct CloudSyncService {
    client: CloudHttpClient,
    credentials: Arc<dyn CredentialStore>,
    api_address: String,
    enabled: bool,
}

impl CloudSyncService {
    pub fn new(
        credentials: Arc<dyn CredentialStore>,
        connect_timeout: Duration,
        request_timeout: Duration,
    ) -> Result<Self, CloudSyncError> {
        Ok(Self {
            client: CloudHttpClient::new(connect_timeout, request_timeout)?,
            credentials,
            api_address: String::new(),
            enabled: false,
        })
    }

    pub fn save_settings(
        &mut self,
        api_address: String,
        key_update: KeyUpdate,
        enabled: bool,
    ) -> Result<CloudSyncSettingsView, CloudSyncError> {
        self.api_address = api_address.trim().to_string();
        self.enabled = enabled;
        match key_update {
            KeyUpdate::KeepExisting => {}
            KeyUpdate::Replace(secret) => {
                self.credentials
                    .write_api_key(&CredentialSlot::CloudSyncApiKey, &secret)
                    .map_err(|e| CloudSyncError::Credential(e.to_string()))?;
            }
            KeyUpdate::Clear => {
                self.credentials
                    .delete_credential(&CredentialSlot::CloudSyncApiKey)
                    .map_err(|e| CloudSyncError::Credential(e.to_string()))?;
            }
        }
        self.settings_view()
    }

    /// 返回脱敏配置视图，绝不暴露 API Key 明文。
    pub fn settings_view(&self) -> Result<CloudSyncSettingsView, CloudSyncError> {
        let has_api_key = self
            .credentials
            .read_api_key(&CredentialSlot::CloudSyncApiKey)
            .map_err(|e| CloudSyncError::Credential(e.to_string()))?
            .is_some_and(|v| !v.trim().is_empty());
        Ok(CloudSyncSettingsView {
            api_address: self.api_address.clone(),
            enabled: self.enabled,
            has_api_key,
        })
    }

    /// 构造经核心白名单过滤后的推送载荷，并仅在请求瞬间从凭据库读取 API Key。
    pub fn sync_now(
        &self,
        categories: Vec<Category>,
        category_items: Vec<CategoryItem>,
        tombstones: Vec<Tombstone>,
    ) -> Result<CloudPushPayload, CloudSyncError> {
        if !self.enabled || self.api_address.is_empty() {
            return Err(CloudSyncError::NotConfigured);
        }
        let filtered = build_filtered_cloud_payload(categories, category_items, tombstones);
        let api_key = self
            .credentials
            .read_api_key(&CredentialSlot::CloudSyncApiKey)
            .map_err(|e| CloudSyncError::Credential(e.to_string()))?
            .unwrap_or_default();
        self.client
            .push_categories(&self.api_address, &api_key, &filtered)?;
        Ok(filtered)
    }
}
