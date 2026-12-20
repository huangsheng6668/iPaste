//! 真实跨平台全局热键管理（兼容 `CommandOrControl+Shift+V` / `CommandOrControl+Shift+O` 语法）。

use std::str::FromStr;
use std::sync::{Arc, Mutex};

use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use ipaste_core::error::AppError;

use crate::ports::HotkeyPort;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HotkeyAction {
    ToggleMainPanel,
    TriggerOcr,
}

/// 将 iPaste 跨平台快捷键字符串（如 `CommandOrControl+Shift+V`）转换为当前平台的 `HotKey`。
pub fn parse_hotkey_spec(spec: &str) -> Result<HotKey, AppError> {
    let normalized = normalize_platform_shortcut(spec);
    HotKey::from_str(&normalized)
        .map_err(|e| AppError::invalid_input(format!("无法解析快捷键 `{spec}`：{e}")))
}

pub fn normalize_platform_shortcut(spec: &str) -> String {
    spec.split('+')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|part| match part.to_ascii_lowercase().as_str() {
            "commandorcontrol" | "cmdorctrl" => {
                #[cfg(target_os = "macos")]
                {
                    "Super".to_string()
                }
                #[cfg(not(target_os = "macos"))]
                {
                    "Control".to_string()
                }
            }
            "cmd" | "command" | "meta" | "super" => "Super".to_string(),
            "ctrl" | "control" => "Control".to_string(),
            "option" | "alt" => "Alt".to_string(),
            "shift" => "Shift".to_string(),
            other => other.to_ascii_uppercase(),
        })
        .collect::<Vec<_>>()
        .join("+")
}

#[derive(Debug, Default)]
struct HotkeyIds {
    main_id: Option<u32>,
    ocr_id: Option<u32>,
    main_hotkey: Option<HotKey>,
    ocr_hotkey: Option<HotKey>,
    enabled: bool,
}

/// 运行于主消息线程的全局热键宿主：负责向 OS 注册/注销热键并轮询按键按下事件。
pub struct NativeHotkeyHost {
    manager: GlobalHotKeyManager,
    ids: Arc<Mutex<HotkeyIds>>,
}

impl NativeHotkeyHost {
    pub fn new(main_shortcut: &str, ocr_shortcut: &str) -> Result<Self, AppError> {
        let manager = GlobalHotKeyManager::new()
            .map_err(|e| AppError::internal(format!("初始化系统全局热键管理器失败：{e}")))?;
        let ids = Arc::new(Mutex::new(HotkeyIds {
            enabled: true,
            ..HotkeyIds::default()
        }));
        let host = Self { manager, ids };
        // 注册失败不阻断启动（例如与其他软件快捷键冲突时用户仍可从托盘打开并在设置修改）
        let _ = host.register_main(main_shortcut);
        let _ = host.register_ocr(ocr_shortcut);
        Ok(host)
    }

    pub fn register_main(&self, spec: &str) -> Result<(), AppError> {
        let parsed = parse_hotkey_spec(spec)?;
        let mut guard = self
            .ids
            .lock()
            .map_err(|_| AppError::internal("热键状态锁中毒"))?;
        if let Some(prev) = guard.main_hotkey.take() {
            let _ = self.manager.unregister(prev);
        }
        if guard.enabled {
            self.manager
                .register(parsed)
                .map_err(|e| AppError::invalid_input(format!("注册快捷键 `{spec}` 失败：{e}")))?;
        }
        guard.main_id = Some(parsed.id());
        guard.main_hotkey = Some(parsed);
        Ok(())
    }

    pub fn register_ocr(&self, spec: &str) -> Result<(), AppError> {
        let parsed = parse_hotkey_spec(spec)?;
        let mut guard = self
            .ids
            .lock()
            .map_err(|_| AppError::internal("热键状态锁中毒"))?;
        if let Some(prev) = guard.ocr_hotkey.take() {
            let _ = self.manager.unregister(prev);
        }
        if guard.enabled {
            self.manager.register(parsed).map_err(|e| {
                AppError::invalid_input(format!("注册 OCR 快捷键 `{spec}` 失败：{e}"))
            })?;
        }
        guard.ocr_id = Some(parsed.id());
        guard.ocr_hotkey = Some(parsed);
        Ok(())
    }

    pub fn unregister_all(&self) {
        if let Ok(mut guard) = self.ids.lock() {
            if let Some(hk) = guard.main_hotkey.take() {
                let _ = self.manager.unregister(hk);
            }
            if let Some(hk) = guard.ocr_hotkey.take() {
                let _ = self.manager.unregister(hk);
            }
            guard.main_id = None;
            guard.ocr_id = None;
        }
    }

    /// 非阻塞拉取本帧收到的全局热键触发事件（仅响应 Pressed，忽略 Released）。
    pub fn poll_actions(&self) -> Vec<HotkeyAction> {
        let (main_id, ocr_id) = self
            .ids
            .lock()
            .map(|g| (g.main_id, g.ocr_id))
            .unwrap_or((None, None));
        let mut actions = Vec::new();
        while let Ok(ev) = GlobalHotKeyEvent::receiver().try_recv() {
            if ev.state != HotKeyState::Pressed {
                continue;
            }
            if Some(ev.id) == main_id {
                actions.push(HotkeyAction::ToggleMainPanel);
            } else if Some(ev.id) == ocr_id {
                actions.push(HotkeyAction::TriggerOcr);
            }
        }
        actions
    }
}

impl Drop for NativeHotkeyHost {
    fn drop(&mut self) {
        self.unregister_all();
    }
}

/// 跨线程安全的 `HotkeyPort` 命令队列桥接，供后台 `AppCommands` 异步通知主线程热键宿主变更。
#[derive(Debug, Clone)]
pub enum HotkeyCommand {
    UpdateMain(String),
    UpdateOcr(String),
    SetEnabled(bool),
    UnregisterAll,
}

#[derive(Debug, Default)]
pub struct QueuedHotkeyPort {
    queue: Mutex<Vec<HotkeyCommand>>,
}

impl QueuedHotkeyPort {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn drain_commands(&self) -> Vec<HotkeyCommand> {
        self.queue
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default()
    }
}

impl HotkeyPort for QueuedHotkeyPort {
    fn update_main_shortcut(&self, shortcut: &str) -> Result<(), AppError> {
        parse_hotkey_spec(shortcut)?;
        if let Ok(mut q) = self.queue.lock() {
            q.push(HotkeyCommand::UpdateMain(shortcut.to_string()));
        }
        Ok(())
    }

    fn update_ocr_shortcut(&self, shortcut: &str) -> Result<(), AppError> {
        parse_hotkey_spec(shortcut)?;
        if let Ok(mut q) = self.queue.lock() {
            q.push(HotkeyCommand::UpdateOcr(shortcut.to_string()));
        }
        Ok(())
    }

    fn set_enabled(&self, enabled: bool) -> Result<(), AppError> {
        if let Ok(mut q) = self.queue.lock() {
            q.push(HotkeyCommand::SetEnabled(enabled));
        }
        Ok(())
    }

    fn unregister_all(&self) {
        if let Ok(mut q) = self.queue.lock() {
            q.push(HotkeyCommand::UnregisterAll);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_default_ipaste_shortcuts() {
        assert!(parse_hotkey_spec("CommandOrControl+Shift+V").is_ok());
        assert!(parse_hotkey_spec("CommandOrControl+Shift+O").is_ok());
        assert!(parse_hotkey_spec("Alt+Space").is_ok());
        assert!(parse_hotkey_spec("NotAKey+++").is_err());
    }
}
