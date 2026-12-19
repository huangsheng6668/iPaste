//! 系统权限状态契约：辅助功能（直接粘贴）与屏幕录制（截图 OCR）独立判定，
//! 任一权限被拒绝时基础剪贴板历史与复制能力仍保持可用。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionKind {
    Accessibility,
    ScreenRecording,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionStatus {
    Granted,
    Denied,
    RequestNeeded,
    Unsupported,
}

impl PermissionStatus {
    pub fn is_granted(self) -> bool {
        matches!(self, Self::Granted)
    }

    pub fn as_label(self) -> &'static str {
        match self {
            Self::Granted => "Granted",
            Self::Denied => "Denied",
            Self::RequestNeeded => "Request Needed",
            Self::Unsupported => "Unsupported",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionSnapshot {
    pub accessibility: PermissionStatus,
    pub screen_recording: PermissionStatus,
}

impl PermissionSnapshot {
    /// 即使辅助功能与屏幕录制均被拒绝，剪贴板历史捕获与查看复制仍保持可用。
    pub fn clipboard_history_usable(&self) -> bool {
        true
    }

    pub fn can_direct_paste(&self) -> bool {
        self.accessibility.is_granted()
    }

    pub fn can_screenshot_ocr(&self) -> bool {
        self.screen_recording.is_granted()
    }
}

pub trait PermissionPort: Send + Sync {
    fn status(&self, kind: PermissionKind) -> PermissionStatus;

    fn snapshot(&self) -> PermissionSnapshot {
        PermissionSnapshot {
            accessibility: self.status(PermissionKind::Accessibility),
            screen_recording: self.status(PermissionKind::ScreenRecording),
        }
    }
}

/// 用于测试与隔离 Preview 的静态权限端口（绝不触发系统权限弹窗）。
#[derive(Debug, Clone, Copy)]
pub struct StaticPermissionPort {
    pub accessibility: PermissionStatus,
    pub screen_recording: PermissionStatus,
}

impl PermissionPort for StaticPermissionPort {
    fn status(&self, kind: PermissionKind) -> PermissionStatus {
        match kind {
            PermissionKind::Accessibility => self.accessibility,
            PermissionKind::ScreenRecording => self.screen_recording,
        }
    }
}
