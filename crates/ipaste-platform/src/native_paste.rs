//! 真实跨平台粘贴驱动（记住先前前台窗口/应用 → 写剪贴板 → 恢复焦点 → 投递 Ctrl+V / Cmd+V）。

use std::sync::Arc;
use std::thread;
use std::time::Duration;

use enigo::{
    Direction::{Click, Press, Release},
    Enigo, Key, Keyboard, Settings,
};
use ipaste_core::error::AppError;
use ipaste_core::model::{PasteRequest, PasteResult};

use crate::ports::{ClipboardPort, PastePort, PasteWrite};

pub(crate) fn cancelled_paste() -> PasteResult {
    PasteResult {
        copied_to_clipboard: false,
        pasted_to_target: false,
        fallback_reason: Some("面板或剪贴板已变化，取消了排队中的粘贴".into()),
    }
}

/// Captured before GPUI takes focus. Never shared between panel openings.
pub struct PasteTarget {
    #[cfg(any(windows, target_os = "macos"))]
    pid: u32,
    #[cfg(windows)]
    hwnd: isize,
    #[cfg(target_os = "macos")]
    window: mac::Window,
}

pub struct NativePastePort {
    clipboard: Arc<dyn ClipboardPort>,
}

impl NativePastePort {
    pub fn new(clipboard: Arc<dyn ClipboardPort>) -> Self {
        Self { clipboard }
    }
}

impl PastePort for NativePastePort {
    fn capture_frontmost_target(&self) -> Option<PasteTarget> {
        platform::capture()
    }

    fn apply_clip(
        &self,
        request: &PasteRequest,
        target: Option<&PasteTarget>,
    ) -> Result<PasteResult, AppError> {
        self.apply_clip_if_current(request, target, &|| true, &|| true)
    }

    fn apply_clip_if_current(
        &self,
        request: &PasteRequest,
        target: Option<&PasteTarget>,
        can_write: &dyn Fn() -> bool,
        current: &dyn Fn() -> bool,
    ) -> Result<PasteResult, AppError> {
        let ready = || current() && can_write();
        if !ready() {
            return Ok(cancelled_paste());
        }
        let PasteWrite::Written(written) = self.clipboard.write_for_paste(request, &ready)? else {
            return Ok(cancelled_paste());
        };
        let result = target
            .ok_or_else(|| "无法确认原窗口，已仅复制到剪贴板".to_string())
            .and_then(|target| {
                let focus = || platform::focus(target);
                let unchanged = || {
                    written.is_some() && written == self.clipboard.current_change_id() && current()
                };
                deliver(
                    focus,
                    unchanged,
                    || paste_keys_held(false),
                    || platform::restore(target),
                    || send_paste_shortcut(|| focus() == Focus::Target && unchanged()),
                )
            });
        Ok(PasteResult {
            copied_to_clipboard: true,
            pasted_to_target: result.is_ok(),
            fallback_reason: result.err(),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Focus {
    Ours,
    Target,
    Other,
    Transition,
}

fn deliver(
    focus: impl Fn() -> Focus,
    still_current: impl Fn() -> bool,
    modifiers_held: impl Fn() -> bool,
    restore: impl FnOnce(),
    send: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    // Never steal focus from a third application, even during a slow clipboard write.
    let mut activate = Some(restore);
    for _ in 0..25 {
        let current = focus();
        if !still_current() {
            return Err("面板或剪贴板已变化，未自动粘贴".into());
        }
        match current {
            Focus::Other => break,
            // The hotkey used to open the panel may still be down. Do not combine
            // it with Paste or synthesize a release for the user's own Ctrl.
            _ if modifiers_held() => {}
            _ if !still_current() => return Err("面板或剪贴板已变化，未自动粘贴".into()),
            Focus::Ours => {
                if let Some(restore) = activate.take() {
                    restore()
                }
            }
            Focus::Target => return send(),
            Focus::Transition => {}
        }
        thread::sleep(Duration::from_millis(10));
    }
    Err("未能确认原窗口，已仅复制到剪贴板".into())
}

#[cfg(windows)]
mod platform {
    use super::{Focus, PasteTarget};
    use windows_sys::Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{
            GetForegroundWindow, GetWindowThreadProcessId, SetForegroundWindow,
        },
    };

    fn owner(hwnd: HWND) -> u32 {
        let mut pid = 0;
        if !hwnd.is_null() {
            unsafe {
                GetWindowThreadProcessId(hwnd, &mut pid);
            }
        }
        pid
    }

    pub fn capture() -> Option<PasteTarget> {
        let hwnd = unsafe { GetForegroundWindow() };
        let pid = owner(hwnd);
        (pid != 0 && pid != std::process::id()).then_some(PasteTarget {
            pid,
            hwnd: hwnd as isize,
        })
    }

    pub fn focus(target: &PasteTarget) -> Focus {
        let hwnd = unsafe { GetForegroundWindow() };
        let pid = owner(hwnd);
        if hwnd.is_null() {
            Focus::Transition
        } else if pid == std::process::id() {
            Focus::Ours
        } else if pid == target.pid && hwnd as isize == target.hwnd {
            Focus::Target
        } else {
            Focus::Other
        }
    }

    pub fn restore(target: &PasteTarget) {
        let hwnd = target.hwnd as HWND;
        if owner(hwnd) == target.pid && focus(target) == Focus::Ours {
            unsafe {
                SetForegroundWindow(hwnd);
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
use mac as platform;

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    use super::{Focus, PasteTarget};
    pub fn capture() -> Option<PasteTarget> {
        None
    }
    pub fn focus(_: &PasteTarget) -> Focus {
        Focus::Other
    }
    pub fn restore(_: &PasteTarget) {}
}

#[cfg(windows)]
fn paste_keys_held(own_ctrl: bool) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VK_V,
    };
    // Only inspect the paste chord and modifiers during this request.
    // An extra Shift after Ctrl would trigger the default global panel key.
    [VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN, VK_V]
        .into_iter()
        .filter(|vk| !own_ctrl || *vk != VK_CONTROL)
        .any(|vk| unsafe { GetAsyncKeyState(i32::from(vk)) } < 0)
}

#[cfg(not(windows))]
fn paste_keys_held(_: bool) -> bool {
    false
}

fn send_paste_shortcut(still_ready: impl Fn() -> bool) -> Result<(), String> {
    let mut enigo = Enigo::new(&Settings::default()).map_err(permission_error)?;
    paste_chord(
        |pressed| still_ready() && !paste_keys_held(pressed),
        |key, direction| enigo.key(key, direction).map_err(permission_error),
    )
}

fn paste_chord(
    still_ready: impl Fn(bool) -> bool,
    mut key: impl FnMut(Key, enigo::Direction) -> Result<(), String>,
) -> Result<(), String> {
    if !still_ready(false) {
        return Err("焦点、剪贴板或按键状态已变化，未自动粘贴".into());
    }

    #[cfg(target_os = "macos")]
    let (modifier, paste) = (Key::Meta, Key::Other(9));
    // Use VK_V rather than mapping the character through the current keyboard layout.
    #[cfg(windows)]
    let (modifier, paste) = (Key::Control, Key::V);
    #[cfg(not(any(windows, target_os = "macos")))]
    let (modifier, paste) = (Key::Control, Key::Unicode('v'));

    key(modifier, Press)?;
    // A different window or clipboard revision can become active after Press.
    // Release our modifier even on cancellation or a failed click.
    let paste_res = if still_ready(true) {
        key(paste, Click)
    } else {
        Err("焦点、剪贴板或按键状态已变化，未自动粘贴".into())
    };
    let release_res = key(modifier, Release);
    paste_res?;
    release_res
}

fn permission_error(error: impl ToString) -> String {
    let message = error.to_string();
    if message.to_lowercase().contains("permission") {
        "已复制到剪贴板；自动粘贴需要系统辅助功能权限。".to_string()
    } else {
        message
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn target_change_during_modifier_press_releases_without_pasting() {
        let ready = Cell::new(true);
        let mut keys = Vec::new();
        let result = paste_chord(
            |_| ready.get(),
            |_, direction| {
                keys.push(direction);
                ready.set(false);
                Ok(())
            },
        );
        assert_eq!(keys, [Press, Release]);
        assert!(result.is_err());
    }

    #[cfg(windows)]
    #[test]
    fn windows_paste_uses_the_virtual_key_independently_of_the_input_language() {
        let mut keys = Vec::new();
        paste_chord(
            |_| true,
            |key, direction| {
                keys.push((key, direction));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(
            keys,
            [
                (Key::Control, Press),
                (Key::V, Click),
                (Key::Control, Release)
            ]
        );
    }

    #[test]
    fn newly_held_shortcut_keys_interrupt_the_chord_after_ctrl() {
        let mut keys = Vec::new();
        let result = paste_chord(
            |pressed| !pressed,
            |_, direction| {
                keys.push(direction);
                Ok(())
            },
        );
        assert!(result.is_err());
        assert_eq!(keys, [Press, Release]);
    }

    #[test]
    fn panel_reopened_during_modifier_check_cancels_before_focus_or_keys() {
        for focus in [Focus::Ours, Focus::Target] {
            let live = Cell::new(true);
            let result = deliver(
                || focus,
                || live.get(),
                || {
                    live.set(false);
                    false
                },
                || panic!("a newer panel would lose focus"),
                || panic!("unexpected key delivery"),
            );
            assert!(result.is_err());
        }
    }

    #[test]
    fn no_restore_or_send_without_a_current_clipboard_revision() {
        for focus in [Focus::Target, Focus::Ours] {
            assert!(deliver(
                || focus,
                || false,
                || false,
                || panic!("unexpected activation"),
                || panic!("stale clipboard"),
            )
            .is_err());
        }
    }

    #[test]
    fn wait_for_hotkey_release_and_abandon_if_clipboard_changed() {
        for changed in [true, false] {
            let held = Cell::new(true);
            let sent = Cell::new(false);
            let result = deliver(
                || Focus::Target,
                || !changed || held.get(),
                || held.replace(false),
                || panic!("target already active"),
                || {
                    assert!(!held.get());
                    sent.set(true);
                    Ok(())
                },
            );
            assert_eq!(result.is_ok(), !changed);
            assert_eq!(sent.get(), !changed);
        }
    }

    #[test]
    fn failed_paste_still_releases_the_modifier_and_does_not_retry() {
        let mut keys = Vec::new();
        let result = paste_chord(
            |_| true,
            |_, direction| {
                keys.push(direction);
                if direction == Click {
                    Err("failed".into())
                } else {
                    Ok(())
                }
            },
        );
        assert_eq!(keys, [Press, Click, Release]);
        assert_eq!(result, Err("failed".into()));
    }

    #[test]
    fn changed_window_never_receives_input() {
        for intermediate in [Focus::Ours, Focus::Transition, Focus::Other] {
            let state = Cell::new(intermediate);
            let result = deliver(
                || state.replace(Focus::Other),
                || true,
                || false,
                || {},
                || panic!("misdirected input"),
            );
            assert!(result.is_err());
        }
    }

    #[test]
    fn send_once_only_after_focus_confirmed() {
        let state = Cell::new(Focus::Ours);
        let count = Cell::new(0);
        deliver(
            || state.get(),
            || true,
            || false,
            || state.set(Focus::Target),
            || {
                count.set(count.get() + 1);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(count.get(), 1);
    }
}
