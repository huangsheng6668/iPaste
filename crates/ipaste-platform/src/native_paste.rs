//! 真实跨平台粘贴驱动（记住先前前台窗口/应用 → 写剪贴板 → 恢复焦点 → 投递 Ctrl+V / Cmd+V）。

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use enigo::{
    Direction::{Click, Press, Release},
    Enigo, Key, Keyboard, Settings,
};
use ipaste_core::error::AppError;
use ipaste_core::model::{PasteRequest, PasteResult};

use crate::ports::{ClipboardPort, PastePort};

#[derive(Debug, Default, Clone)]
enum SavedTarget {
    #[default]
    None,
    #[cfg(target_os = "windows")]
    WinHwnd(isize),
    #[cfg(target_os = "macos")]
    MacBundleId(String),
}

/// 真实操作系统粘贴端口：回写剪贴板后恢复前一个聚焦窗口并投递粘贴快捷键；
/// 若平台输入模拟权限不足（如 macOS 辅助功能未授权），安全回落为「已复制到剪贴板」。
pub struct NativePastePort {
    clipboard: Arc<dyn ClipboardPort>,
    saved_target: Mutex<SavedTarget>,
}

impl NativePastePort {
    pub fn new(clipboard: Arc<dyn ClipboardPort>) -> Self {
        Self {
            clipboard,
            saved_target: Mutex::new(SavedTarget::None),
        }
    }
}

impl PastePort for NativePastePort {
    fn capture_frontmost_target(&self) {
        if let Some(target) = query_frontmost_external_target() {
            if let Ok(mut guard) = self.saved_target.lock() {
                *guard = target;
            }
        }
    }

    fn apply_clip(&self, request: &PasteRequest) -> Result<PasteResult, AppError> {
        // 1. 先写入系统剪贴板并记录自写抑制标记
        if request.clip_type == "image" {
            self.clipboard.write_image_file(&request.text)?;
        } else {
            self.clipboard.write_text(&request.text)?;
        }

        // 2. 恢复先前聚焦的目标应用/窗口并等待焦点落稳
        let target = self
            .saved_target
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        restore_target_focus(&target);

        // 3. 投递一次粘贴快捷键（失败时优雅降级，确保剪贴板内容已经可用）
        match send_paste_shortcut() {
            Ok(()) => Ok(PasteResult {
                copied_to_clipboard: true,
                pasted_to_target: true,
                fallback_reason: None,
            }),
            Err(reason) => Ok(PasteResult {
                copied_to_clipboard: true,
                pasted_to_target: false,
                fallback_reason: Some(reason),
            }),
        }
    }
}

#[cfg(target_os = "windows")]
fn query_frontmost_external_target() -> Option<SavedTarget> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };

    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == 0 || pid == std::process::id() {
            return None;
        }
        Some(SavedTarget::WinHwnd(hwnd as isize))
    }
}

#[cfg(target_os = "macos")]
fn query_frontmost_external_target() -> Option<SavedTarget> {
    use objc2_app_kit::NSWorkspace;

    let frontmost = NSWorkspace::sharedWorkspace().frontmostApplication()?;
    if frontmost.processIdentifier() as u32 == std::process::id() {
        return None;
    }
    let bundle_id = frontmost.bundleIdentifier()?.to_string();
    if bundle_id.is_empty() || bundle_id == crate::paths::PRODUCTION_BUNDLE_ID {
        return None;
    }
    Some(SavedTarget::MacBundleId(bundle_id))
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn query_frontmost_external_target() -> Option<SavedTarget> {
    None
}

fn restore_target_focus(target: &SavedTarget) {
    match target {
        SavedTarget::None => {
            thread::sleep(Duration::from_millis(120));
        }
        #[cfg(target_os = "windows")]
        SavedTarget::WinHwnd(raw_hwnd) => {
            use windows_sys::Win32::UI::WindowsAndMessaging::{IsWindow, SetForegroundWindow};
            let hwnd = *raw_hwnd as windows_sys::Win32::Foundation::HWND;
            unsafe {
                if !hwnd.is_null() && IsWindow(hwnd) != 0 {
                    SetForegroundWindow(hwnd);
                }
            }
            thread::sleep(Duration::from_millis(120));
        }
        #[cfg(target_os = "macos")]
        SavedTarget::MacBundleId(bundle_id) => {
            let _ = std::process::Command::new("open")
                .args(["-b", bundle_id.as_str()])
                .status();
            thread::sleep(Duration::from_millis(160));
        }
    }
}

fn send_paste_shortcut() -> Result<(), String> {
    let mut enigo = Enigo::new(&Settings::default()).map_err(permission_error)?;

    #[cfg(target_os = "macos")]
    {
        enigo.key(Key::Meta, Press).map_err(permission_error)?;
        let paste_res = enigo.key(Key::Other(9), Click).map_err(permission_error);
        let release_res = enigo.key(Key::Meta, Release).map_err(permission_error);
        paste_res?;
        release_res?;
    }

    #[cfg(not(target_os = "macos"))]
    {
        enigo.key(Key::Control, Press).map_err(permission_error)?;
        let paste_res = enigo
            .key(Key::Unicode('v'), Click)
            .map_err(permission_error);
        let release_res = enigo.key(Key::Control, Release).map_err(permission_error);
        paste_res?;
        release_res?;
    }

    Ok(())
}

fn permission_error(error: impl ToString) -> String {
    let message = error.to_string();
    if message.to_lowercase().contains("permission") {
        "已复制到剪贴板；自动粘贴需要系统辅助功能权限。".to_string()
    } else {
        message
    }
}
