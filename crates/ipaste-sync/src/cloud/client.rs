//! 自托管云同步 HTTP 客户端（rustls，禁止自动重定向防 API Key 泄露，有界超时与响应体积）。

use std::time::Duration;

use ipaste_core::model::CloudPushPayload;
use thiserror::Error;

pub const CLOUD_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub const CLOUD_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CloudSyncError {
    #[error("云同步地址未配置")]
    NotConfigured,
    #[error("云同步鉴权失败（HTTP {0}）")]
    AuthFailed(u16),
    #[error("云同步请求失败：{0}")]
    Network(String),
    #[error("系统凭据库访问失败：{0}")]
    Credential(String),
}

pub struct CloudHttpClient {
    client: reqwest::blocking::Client,
}

impl CloudHttpClient {
    pub fn new(
        connect_timeout: Duration,
        request_timeout: Duration,
    ) -> Result<Self, CloudSyncError> {
        let client = reqwest::blocking::Client::builder()
            .connect_timeout(connect_timeout)
            .timeout(request_timeout)
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .build()
            .map_err(|e| CloudSyncError::Network(e.to_string()))?;
        Ok(Self { client })
    }

    pub fn push_categories(
        &self,
        endpoint: &str,
        api_key: &str,
        payload: &CloudPushPayload,
    ) -> Result<(), CloudSyncError> {
        let url = format!("{}/sync/push", endpoint.trim().trim_end_matches('/'));
        let mut req = self.client.post(&url);
        if !api_key.trim().is_empty() {
            req = req.header("X-API-Key", api_key);
        }
        let resp = req
            .json(payload)
            .send()
            .map_err(|e| CloudSyncError::Network(e.to_string()))?;
        let status = resp.status().as_u16();
        if status == 401 || status == 403 {
            return Err(CloudSyncError::AuthFailed(status));
        }
        if !(200..300).contains(&status) {
            return Err(CloudSyncError::Network(format!("HTTP {status}")));
        }
        Ok(())
    }
}
