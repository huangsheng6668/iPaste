//! 统一应用错误契约：前后端与原生 UI 共用。
//!
//! 序列化形状固定为 `{ "code": "...", "message": "...", "params": null }`，
//! 前端与 UI 层仅按 `code` 分支，不解析人类可读 `message`。

use serde::{ser::SerializeStruct, Serialize, Serializer};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AppError {
    /// 兜底内部错误（兼容旧 String 错误）。
    #[error("{0}")]
    Internal(String),
    #[error("剪贴板暂时被占用")]
    ClipboardBusy,
    /// 数据目录/路径解析失败（fail closed，不得回落空库）。
    #[error("{0}")]
    PathResolution(String),
    /// 检测到旧版 Tauri 进程仍在运行，阻止接管或迁移。
    #[error("{0}")]
    LegacyProcessRunning(String),
    /// 跨版本迁移租约已被其他更新/安装流程持有。
    #[error("{0}")]
    MigrationLeaseBusy(String),
    /// 同身份单实例锁已被另一个进程持有。
    #[error("{0}")]
    InstanceLockBusy(String),
    /// 系统凭据库读写或设备身份校验失败（损坏身份必须 fail closed）。
    #[error("{0}")]
    Credential(String),
    /// SQLite 存储与备份/校验失败。
    #[error("{0}")]
    Store(String),
    /// 入参校验失败。
    #[error("{0}")]
    InvalidInput(String),
    /// 资源不存在。
    #[error("{0}")]
    NotFound(String),
    /// 截图会话失败；载荷以稳定的原因令牌开头（如 `permission_denied`），后接可读说明。
    #[error("{0}")]
    ScreenshotCapture(String),
}

impl AppError {
    pub fn code(&self) -> &'static str {
        match self {
            AppError::Internal(_) => "internal",
            AppError::ClipboardBusy => "clipboard_busy",
            AppError::PathResolution(_) => "path_resolution",
            AppError::LegacyProcessRunning(_) => "legacy_process_running",
            AppError::MigrationLeaseBusy(_) => "migration_lease_busy",
            AppError::InstanceLockBusy(_) => "instance_lock_busy",
            AppError::Credential(_) => "credential_error",
            AppError::Store(_) => "store_error",
            AppError::InvalidInput(_) => "invalid_input",
            AppError::NotFound(_) => "not_found",
            AppError::ScreenshotCapture(_) => "screenshot_capture",
        }
    }

    pub fn params(&self) -> serde_json::Value {
        serde_json::Value::Null
    }

    pub fn internal(message: impl Into<String>) -> Self {
        AppError::Internal(message.into())
    }

    pub fn path_resolution(message: impl Into<String>) -> Self {
        AppError::PathResolution(message.into())
    }

    pub fn legacy_process_running(message: impl Into<String>) -> Self {
        AppError::LegacyProcessRunning(message.into())
    }

    pub fn migration_lease_busy(message: impl Into<String>) -> Self {
        AppError::MigrationLeaseBusy(message.into())
    }

    pub fn instance_lock_busy(message: impl Into<String>) -> Self {
        AppError::InstanceLockBusy(message.into())
    }

    pub fn credential(message: impl Into<String>) -> Self {
        AppError::Credential(message.into())
    }

    pub fn store(message: impl Into<String>) -> Self {
        AppError::Store(message.into())
    }

    pub fn invalid_input(message: impl Into<String>) -> Self {
        AppError::InvalidInput(message.into())
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        AppError::NotFound(message.into())
    }

    pub fn screenshot_capture(reason: impl Into<String>) -> Self {
        AppError::ScreenshotCapture(reason.into())
    }
}

impl From<String> for AppError {
    fn from(message: String) -> Self {
        AppError::Internal(message)
    }
}

impl From<&str> for AppError {
    fn from(message: &str) -> Self {
        AppError::Internal(message.to_string())
    }
}

impl Serialize for AppError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut state = serializer.serialize_struct("AppError", 3)?;
        state.serialize_field("code", self.code())?;
        state.serialize_field("message", &self.to_string())?;
        state.serialize_field("params", &self.params())?;
        state.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_converts_to_internal() {
        let error: AppError = "无效的放大窗口标签".to_string().into();
        let json = serde_json::to_value(&error).unwrap();
        assert_eq!(json["code"], "internal");
        assert_eq!(json["message"], "无效的放大窗口标签");
        assert!(json["params"].is_null());
    }

    #[test]
    fn typed_error_codes_are_stable() {
        assert_eq!(AppError::path_resolution("x").code(), "path_resolution");
        assert_eq!(
            AppError::legacy_process_running("x").code(),
            "legacy_process_running"
        );
        assert_eq!(
            AppError::instance_lock_busy("x").code(),
            "instance_lock_busy"
        );
        assert_eq!(AppError::credential("x").code(), "credential_error");
        assert_eq!(
            AppError::screenshot_capture("cancelled").code(),
            "screenshot_capture"
        );
    }
}
