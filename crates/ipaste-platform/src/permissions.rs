//! 系统权限状态契约与原生平台探测/引导实现：
//! - 辅助功能（直接粘贴）与屏幕录制（截图 OCR）独立判定；
//! - 任一权限被拒绝时基础剪贴板历史与复制能力仍保持可用；
//! - macOS 经 `ApplicationServices` / `CoreGraphics` 实时检测并触发系统弹窗与隐私设置页；
//! - Windows 标准桌面会话默认放行，点击可跳转对应系统设置页。

use ipaste_core::error::AppError;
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

    /// 主动触发系统授权引导（若平台支持），并打开对应系统设置面板，返回请求后的最新状态。
    fn request(&self, kind: PermissionKind) -> Result<PermissionStatus, AppError> {
        Ok(self.status(kind))
    }

    /// 打开对应权限的系统设置页面。
    fn open_system_settings(&self, _kind: PermissionKind) -> Result<(), AppError> {
        Ok(())
    }
}

/// 用于测试与隔离 Preview 的静态权限端口（绝不触发系统权限弹窗或系统设置）。
#[derive(Debug, Clone, Copy)]
pub struct StaticPermissionPort {
    pub accessibility: PermissionStatus,
    pub screen_recording: PermissionStatus,
}

impl Default for StaticPermissionPort {
    fn default() -> Self {
        Self {
            accessibility: PermissionStatus::Granted,
            screen_recording: PermissionStatus::Granted,
        }
    }
}

impl PermissionPort for StaticPermissionPort {
    fn status(&self, kind: PermissionKind) -> PermissionStatus {
        match kind {
            PermissionKind::Accessibility => self.accessibility,
            PermissionKind::ScreenRecording => self.screen_recording,
        }
    }
}

/// 真实操作系统权限端口（生产运行时使用）。
#[derive(Debug, Default)]
pub struct NativePermissionPort;

impl PermissionPort for NativePermissionPort {
    fn status(&self, kind: PermissionKind) -> PermissionStatus {
        query_native_permission_status(kind)
    }

    fn request(&self, kind: PermissionKind) -> Result<PermissionStatus, AppError> {
        request_native_permission(kind)
    }

    fn open_system_settings(&self, kind: PermissionKind) -> Result<(), AppError> {
        open_native_permission_settings(kind)
    }
}

#[cfg(target_os = "macos")]
mod macos_native {
    use std::ffi::c_void;
    use std::process::Command;

    use ipaste_core::error::AppError;

    use super::{PermissionKind, PermissionStatus};

    type CFTypeRef = *const c_void;
    type CFDictionaryRef = *const c_void;
    type CFAllocatorRef = *const c_void;
    type CFIndex = isize;

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> bool;
        fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> bool;
        static kAXTrustedCheckOptionPrompt: CFTypeRef;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFBooleanTrue: CFTypeRef;
        fn CFDictionaryCreate(
            allocator: CFAllocatorRef,
            keys: *const CFTypeRef,
            values: *const CFTypeRef,
            num_values: CFIndex,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> CFDictionaryRef;
        fn CFRelease(cf: CFTypeRef);
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGPreflightScreenCaptureAccess() -> bool;
        fn CGRequestScreenCaptureAccess() -> bool;
    }

    pub(super) fn query_status(kind: PermissionKind) -> PermissionStatus {
        let granted = match kind {
            PermissionKind::Accessibility => unsafe { AXIsProcessTrusted() },
            PermissionKind::ScreenRecording => unsafe { CGPreflightScreenCaptureAccess() },
        };
        if granted {
            PermissionStatus::Granted
        } else {
            PermissionStatus::RequestNeeded
        }
    }

    pub(super) fn request_permission(kind: PermissionKind) -> Result<PermissionStatus, AppError> {
        let granted = match kind {
            PermissionKind::Accessibility => unsafe {
                let keys = [kAXTrustedCheckOptionPrompt];
                let values = [kCFBooleanTrue];
                let dict = CFDictionaryCreate(
                    std::ptr::null(),
                    keys.as_ptr(),
                    values.as_ptr(),
                    1,
                    std::ptr::null(),
                    std::ptr::null(),
                );
                if dict.is_null() {
                    AXIsProcessTrusted()
                } else {
                    let trusted = AXIsProcessTrustedWithOptions(dict);
                    CFRelease(dict);
                    trusted
                }
            },
            PermissionKind::ScreenRecording => unsafe { CGRequestScreenCaptureAccess() },
        };
        let _ = open_settings(kind);
        Ok(if granted {
            PermissionStatus::Granted
        } else {
            PermissionStatus::RequestNeeded
        })
    }

    pub(super) fn open_settings(kind: PermissionKind) -> Result<(), AppError> {
        let uri = match kind {
            PermissionKind::Accessibility => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
            }
            PermissionKind::ScreenRecording => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
            }
        };
        Command::new("open")
            .arg(uri)
            .spawn()
            .map_err(|e| AppError::internal(format!("打开 macOS 系统设置失败：{e}")))?;
        Ok(())
    }
}

#[cfg(target_os = "macos")]
fn query_native_permission_status(kind: PermissionKind) -> PermissionStatus {
    macos_native::query_status(kind)
}

#[cfg(target_os = "macos")]
fn request_native_permission(kind: PermissionKind) -> Result<PermissionStatus, AppError> {
    macos_native::request_permission(kind)
}

#[cfg(target_os = "macos")]
fn open_native_permission_settings(kind: PermissionKind) -> Result<(), AppError> {
    macos_native::open_settings(kind)
}

#[cfg(target_os = "windows")]
fn query_native_permission_status(_kind: PermissionKind) -> PermissionStatus {
    // Windows 标准桌面会话默认允许 SendInput 与屏幕捕获，无需 macOS 式 TCC 弹窗授权
    PermissionStatus::Granted
}

#[cfg(target_os = "windows")]
fn request_native_permission(kind: PermissionKind) -> Result<PermissionStatus, AppError> {
    open_native_permission_settings(kind)?;
    Ok(PermissionStatus::Granted)
}

#[cfg(target_os = "windows")]
fn open_native_permission_settings(kind: PermissionKind) -> Result<(), AppError> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let uri = match kind {
        PermissionKind::Accessibility => "ms-settings:easeofaccess-keyboard",
        PermissionKind::ScreenRecording => "ms-settings:privacy",
    };
    std::process::Command::new("cmd")
        .args(["/C", "start", "", uri])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| AppError::internal(format!("打开 Windows 系统设置失败：{e}")))?;
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn query_native_permission_status(_kind: PermissionKind) -> PermissionStatus {
    PermissionStatus::Unsupported
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn request_native_permission(kind: PermissionKind) -> Result<PermissionStatus, AppError> {
    Ok(query_native_permission_status(kind))
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn open_native_permission_settings(_kind: PermissionKind) -> Result<(), AppError> {
    Ok(())
}
