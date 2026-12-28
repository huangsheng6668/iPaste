//! 真实跨平台全局热键管理（兼容 `CommandOrControl+Shift+V` / `CommandOrControl+Shift+O` 语法）。

use std::str::FromStr;
use std::sync::{mpsc, Arc, Mutex};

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

/// Compare the actual platform bindings, including aliases and modifier order.
/// Keep the portable fallback for malformed shortcuts from older installations.
pub fn shortcuts_conflict(a: &str, b: &str) -> bool {
    match (parse_hotkey_spec(a), parse_hotkey_spec(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => ipaste_core::util::shortcuts_conflict(a, b),
    }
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
            "space" | "spacebar" | " " => "Space".to_string(),
            "enter" | "return" => "Enter".to_string(),
            "tab" => "Tab".to_string(),
            "backspace" => "Backspace".to_string(),
            "delete" => "Delete".to_string(),
            "home" => "Home".to_string(),
            "end" => "End".to_string(),
            "pageup" => "PageUp".to_string(),
            "pagedown" => "PageDown".to_string(),
            "insert" => "Insert".to_string(),
            "up" | "arrowup" => "ArrowUp".to_string(),
            "down" | "arrowdown" => "ArrowDown".to_string(),
            "left" | "arrowleft" => "ArrowLeft".to_string(),
            "right" | "arrowright" => "ArrowRight".to_string(),
            "," | "comma" => "Comma".to_string(),
            "." | "period" => "Period".to_string(),
            "/" | "slash" => "Slash".to_string(),
            ";" | "semicolon" => "Semicolon".to_string(),
            "'" | "quote" => "Quote".to_string(),
            "[" | "bracketleft" => "BracketLeft".to_string(),
            "]" | "bracketright" => "BracketRight".to_string(),
            "\\" | "backslash" => "Backslash".to_string(),
            "-" | "minus" => "Minus".to_string(),
            "=" | "equal" => "Equal".to_string(),
            "`" | "backquote" => "Backquote".to_string(),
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
    main_spec: Option<String>,
    ocr_spec: Option<String>,
    enabled: bool,
}

impl HotkeyIds {
    fn action(&self, id: u32) -> Option<HotkeyAction> {
        if !self.enabled {
            None
        } else if self.main_id == Some(id) {
            Some(HotkeyAction::ToggleMainPanel)
        } else if self.ocr_id == Some(id) {
            Some(HotkeyAction::TriggerOcr)
        } else {
            None
        }
    }
}

fn pressed_id(event: GlobalHotKeyEvent) -> Option<u32> {
    (event.state == HotKeyState::Pressed).then_some(event.id)
}

/// 运行于主消息线程的全局热键宿主，负责向系统注册快捷键及解析按下事件。
pub struct NativeHotkeyHost {
    manager: GlobalHotKeyManager,
    ids: Arc<Mutex<HotkeyIds>>,
}

impl NativeHotkeyHost {
    /// global-hotkey 仅接受一次进程级回调。生产入口在创建宿主前安装，回调只转发 ID，
    /// 设置页录制、改绑或撤销后，由主线程按最新注册状态决定是否执行。
    pub fn on_press(send: impl Fn(u32) + Send + Sync + 'static) {
        GlobalHotKeyEvent::set_event_handler(Some(move |event| {
            if let Some(id) = pressed_id(event) {
                send(id);
            }
        }));
    }

    pub fn new(main_shortcut: &str, ocr_shortcut: &str) -> Result<Self, AppError> {
        let manager = GlobalHotKeyManager::new()
            .map_err(|e| AppError::internal(format!("初始化系统全局热键管理器失败：{e}")))?;
        let ids = Arc::new(Mutex::new(HotkeyIds {
            // A shortcut occupied at startup may be available when recording
            // ends. Keep the saved specs even if the first registration fails.
            main_spec: Some(main_shortcut.to_owned()),
            ocr_spec: Some(ocr_shortcut.to_owned()),
            enabled: true,
            ..HotkeyIds::default()
        }));
        let host = Self { manager, ids };
        // 注册失败不阻断启动（例如与其他软件快捷键冲突时用户仍可从托盘打开并在设置修改）
        let _ = host.register_main(main_shortcut);
        let _ = host.register_ocr(ocr_shortcut);
        Ok(host)
    }

    pub fn bindings_ready(&self) -> bool {
        self.ids
            .lock()
            .is_ok_and(|s| s.main_id.is_some() && s.ocr_id.is_some())
    }

    pub fn register_main(&self, spec: &str) -> Result<(), AppError> {
        self.register(HotkeyAction::ToggleMainPanel, spec)
    }

    pub fn register_ocr(&self, spec: &str) -> Result<(), AppError> {
        self.register(HotkeyAction::TriggerOcr, spec)
    }

    fn register(&self, action: HotkeyAction, spec: &str) -> Result<(), AppError> {
        let parsed = parse_hotkey_spec(spec)?;
        let mut guard = self
            .ids
            .lock()
            .map_err(|_| AppError::internal("热键状态锁中毒"))?;
        if !guard.enabled {
            return Err(AppError::internal("请先结束快捷键录制"));
        }
        let other_id = match action {
            HotkeyAction::ToggleMainPanel => guard.ocr_id,
            HotkeyAction::TriggerOcr => guard.main_id,
        };
        if other_id == Some(parsed.id()) {
            return Err(AppError::invalid_input(
                "主面板快捷键与截图 OCR 快捷键不能相同",
            ));
        }
        let (key, id, saved) = match action {
            HotkeyAction::ToggleMainPanel => {
                let s = &mut *guard;
                (&mut s.main_hotkey, &mut s.main_id, &mut s.main_spec)
            }
            HotkeyAction::TriggerOcr => {
                let s = &mut *guard;
                (&mut s.ocr_hotkey, &mut s.ocr_id, &mut s.ocr_spec)
            }
        };
        // Reserve the replacement before releasing the existing shortcut.
        if *id != Some(parsed.id()) {
            self.manager
                .register(parsed)
                .map_err(|err| AppError::invalid_input(format!("注册快捷键 {spec} 失败：{err}")))?;
            if let Some(old) = *key {
                if let Err(err) = self.manager.unregister(old) {
                    let _ = self.manager.unregister(parsed);
                    return Err(AppError::internal(format!("旧快捷键注销失败：{err}")));
                }
            }
            *key = Some(parsed);
            *id = Some(parsed.id());
        }
        *saved = Some(spec.to_owned());
        Ok(())
    }

    /// 录制快捷键时暂停全局热键（保留 spec 以便恢复），结束后再重新向 OS 注册。
    pub fn set_enabled(&self, enabled: bool) {
        let Ok(mut guard) = self.ids.lock() else {
            return;
        };
        if guard.enabled == enabled {
            return;
        }
        guard.enabled = enabled;
        if !enabled {
            if let Some(hk) = guard.main_hotkey.take() {
                let _ = self.manager.unregister(hk);
            }
            if let Some(hk) = guard.ocr_hotkey.take() {
                let _ = self.manager.unregister(hk);
            }
            guard.main_id = None;
            guard.ocr_id = None;
        } else {
            if let Some(spec) = guard.main_spec.clone() {
                if let Ok(parsed) = parse_hotkey_spec(&spec) {
                    if self.manager.register(parsed).is_ok() {
                        guard.main_id = Some(parsed.id());
                        guard.main_hotkey = Some(parsed);
                    }
                }
            }
            if let Some(spec) = guard.ocr_spec.clone() {
                if let Ok(parsed) = parse_hotkey_spec(&spec) {
                    if guard.main_id != Some(parsed.id()) && self.manager.register(parsed).is_ok() {
                        guard.ocr_id = Some(parsed.id());
                        guard.ocr_hotkey = Some(parsed);
                    }
                }
            }
        }
    }

    pub fn unregister_all(&self) {
        if let Ok(mut guard) = self.ids.lock() {
            guard.enabled = false;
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

    pub fn poll_actions(&self) -> Vec<HotkeyAction> {
        self.actions_for([])
    }

    pub fn actions_for(&self, pressed: impl IntoIterator<Item = u32>) -> Vec<HotkeyAction> {
        // 宿主未安装回调时，global-hotkey 仍使用原来的接收通道。
        let fallback = GlobalHotKeyEvent::receiver()
            .try_iter()
            .filter_map(pressed_id);
        let Ok(ids) = self.ids.lock() else {
            return Vec::new();
        };
        pressed
            .into_iter()
            .chain(fallback)
            .filter_map(|id| ids.action(id))
            .collect()
    }
}

impl Drop for NativeHotkeyHost {
    fn drop(&mut self) {
        self.unregister_all();
    }
}

/// 跨线程安全的 `HotkeyPort` 命令队列桥接，供后台 `AppCommands` 异步通知主线程热键宿主变更。
#[derive(Debug)]
pub enum HotkeyCommand {
    Register(Registration),
    SetEnabled(bool),
    UnregisterAll,
}

type RegistrationReply = mpsc::Sender<Result<(), AppError>>;

#[derive(Debug)]
pub struct Registration {
    action: HotkeyAction,
    spec: String,
    reply: Arc<Mutex<Option<RegistrationReply>>>,
}

impl Registration {
    /// The worker may withdraw an unclaimed request while the event loop is closing.
    pub fn execute(self, host: Option<&NativeHotkeyHost>) {
        self.complete(|action, spec| {
            host.ok_or_else(|| AppError::internal("系统全局热键不可用"))?
                .register(action, spec)
        });
    }

    fn complete(self, register: impl FnOnce(HotkeyAction, &str) -> Result<(), AppError>) {
        let reply = self.reply.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(reply) = reply {
            let _ = reply.send(register(self.action, &self.spec));
        }
    }
}

#[derive(Default)]
pub struct QueuedHotkeyPort {
    queue: Mutex<CommandQueue>,
    wakeup: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>>,
}

#[derive(Debug, Default)]
struct CommandQueue {
    pending: Vec<HotkeyCommand>,
    closed: bool,
}

impl QueuedHotkeyPort {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn on_pending(&self, wake: impl Fn() + Send + Sync + 'static) {
        let _ = self.wakeup.set(Box::new(wake));
    }

    fn enqueue(&self, command: HotkeyCommand) -> Result<(), AppError> {
        let mut queue = self
            .queue
            .lock()
            .map_err(|_| AppError::internal("快捷键队列不可用"))?;
        if queue.closed {
            return Err(AppError::internal("系统快捷键服务已退出"));
        }
        queue.pending.push(command);
        drop(queue);
        if let Some(wake) = self.wakeup.get() {
            wake();
        }
        Ok(())
    }

    fn request(&self, action: HotkeyAction, shortcut: &str) -> Result<(), AppError> {
        parse_hotkey_spec(shortcut)?;
        let (tx, rx) = mpsc::channel();
        let reply = Arc::new(Mutex::new(Some(tx)));
        self.enqueue(HotkeyCommand::Register(Registration {
            action,
            spec: shortcut.to_string(),
            reply: reply.clone(),
        }))?;
        // Only the background worker waits. If the host has already claimed the
        // request, it owns the sender and reports the actual OS result.
        match rx.recv_timeout(std::time::Duration::from_secs(2)) {
            Ok(result) => result,
            Err(_) => {
                if reply
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                    .is_some()
                {
                    return Err(AppError::internal("系统快捷键注册超时"));
                }
                rx.recv()
                    .map_err(|_| AppError::internal("系统快捷键服务已退出"))?
            }
        }
    }

    pub fn drain_commands(&self) -> Vec<HotkeyCommand> {
        self.queue
            .lock()
            .map(|mut q| std::mem::take(&mut q.pending))
            .unwrap_or_default()
    }
}

impl HotkeyPort for QueuedHotkeyPort {
    fn update_main_shortcut(&self, shortcut: &str) -> Result<(), AppError> {
        self.request(HotkeyAction::ToggleMainPanel, shortcut)
    }

    fn update_ocr_shortcut(&self, shortcut: &str) -> Result<(), AppError> {
        self.request(HotkeyAction::TriggerOcr, shortcut)
    }

    fn set_enabled(&self, enabled: bool) -> Result<(), AppError> {
        self.enqueue(HotkeyCommand::SetEnabled(enabled))
    }

    fn unregister_all(&self) {
        let _ = self.enqueue(HotkeyCommand::UnregisterAll);
    }

    fn shutdown(&self) {
        let pending = {
            let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
            if queue.closed {
                return;
            }
            queue.closed = true;
            std::mem::replace(&mut queue.pending, vec![HotkeyCommand::UnregisterAll])
        };
        // The UI thread can now join its worker without waiting on its own event pump.
        for command in pending {
            if let HotkeyCommand::Register(registration) = command {
                registration.complete(|_, _| Err(AppError::internal("系统快捷键服务已退出")));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queued_presses_use_current_bindings_and_ignore_releases() {
        let mut ids = HotkeyIds {
            enabled: true,
            main_id: Some(7),
            ocr_id: Some(11),
            ..Default::default()
        };
        let press = GlobalHotKeyEvent {
            id: 7,
            state: HotKeyState::Pressed,
        };
        assert_eq!(
            pressed_id(GlobalHotKeyEvent {
                state: HotKeyState::Released,
                ..press
            }),
            None
        );
        let pending = pressed_id(press).unwrap();
        assert_eq!(ids.action(pending), Some(HotkeyAction::ToggleMainPanel));
        ids.enabled = false;
        assert_eq!(ids.action(pending), None);
        assert_eq!(ids.action(11), None);
        ids.enabled = true;
        ids.main_id = Some(9);
        assert_eq!(ids.action(pending), None);
        assert_eq!(ids.action(9), Some(HotkeyAction::ToggleMainPanel));
        assert_eq!(ids.action(11), Some(HotkeyAction::TriggerOcr));
    }

    #[test]
    fn aliases_use_the_same_platform_binding_without_merging_distinct_modifiers() {
        assert!(shortcuts_conflict(" Ctrl + Alt + J ", "Option+Control+j"));
        assert!(shortcuts_conflict(
            "Shift+CommandOrControl+,",
            "CmdOrCtrl+Shift+Comma"
        ));
        assert!(!shortcuts_conflict("Shift+Ctrl+V", "Alt+Ctrl+V"));
        assert!(!shortcuts_conflict("Super+K", "Control+K"));
        assert_eq!(
            shortcuts_conflict("CmdOrCtrl+V", "Control+V"),
            !cfg!(target_os = "macos")
        );
        assert!(!shortcuts_conflict("unknown+foo", "unknown+bar"));
    }

    #[test]
    fn parses_default_ipaste_shortcuts() {
        assert!(parse_hotkey_spec("CommandOrControl+Shift+V").is_ok());
        assert!(parse_hotkey_spec("CommandOrControl+Shift+O").is_ok());
        assert!(parse_hotkey_spec("Alt+Space").is_ok());
        assert!(parse_hotkey_spec("Ctrl+Alt+F2").is_ok());
        assert!(parse_hotkey_spec("Control+Shift+Comma").is_ok());
        assert!(parse_hotkey_spec("Control+Alt+Up").is_ok());
        assert!(parse_hotkey_spec("NotAKey+++").is_err());
    }

    #[test]
    fn shutdown_releases_pending_registrations_and_rejects_late_work() {
        let port = QueuedHotkeyPort::new();
        std::thread::scope(|scope| {
            port.set_enabled(false).unwrap();
            let worker = scope.spawn(|| port.update_main_shortcut("Control+Shift+K"));
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
            while port.queue.lock().unwrap().pending.len() != 2 {
                assert!(std::time::Instant::now() < deadline);
                std::thread::yield_now();
            }
            port.shutdown();
            let error = worker.join().unwrap().unwrap_err();
            assert!(error.to_string().contains("已退出"));
        });
        port.shutdown();
        assert!(port.set_enabled(true).is_err());
        assert!(port.update_ocr_shortcut("Control+Shift+O").is_err());
        assert!(matches!(
            port.drain_commands().as_slice(),
            [HotkeyCommand::UnregisterAll]
        ));
        assert!(port.drain_commands().is_empty());
    }

    #[test]
    fn queued_hotkey_port_records_update_and_toggle_commands() {
        let port = QueuedHotkeyPort::new();
        assert!(port.update_main_shortcut("NotAKey+++").is_err());
        assert!(port.drain_commands().is_empty());

        std::thread::scope(|scope| {
            let worker = scope.spawn(|| {
                assert!(port.update_main_shortcut("CommandOrControl+Alt+K").is_err());
                port.update_ocr_shortcut("Control+Shift+Comma").unwrap();
            });
            for expected in [HotkeyAction::ToggleMainPanel, HotkeyAction::TriggerOcr] {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
                let cmd = loop {
                    if let Some(cmd) = port.drain_commands().pop() {
                        break cmd;
                    }
                    assert!(std::time::Instant::now() < deadline);
                    std::thread::yield_now();
                };
                let HotkeyCommand::Register(req) = cmd else {
                    panic!()
                };
                req.complete(|action, _| {
                    assert_eq!(action, expected);
                    if action == HotkeyAction::ToggleMainPanel {
                        Err(AppError::invalid_input("occupied"))
                    } else {
                        Ok(())
                    }
                });
            }
            worker.join().unwrap();
        });
        port.set_enabled(false).unwrap();
        port.set_enabled(true).unwrap();
        port.unregister_all();
        assert!(matches!(
            port.drain_commands().as_slice(),
            [
                HotkeyCommand::SetEnabled(false),
                HotkeyCommand::SetEnabled(true),
                HotkeyCommand::UnregisterAll
            ]
        ));
        assert!(port.drain_commands().is_empty());
    }

    #[test]
    fn command_wakeup_runs_after_unlocking_and_stops_after_shutdown() {
        let port = Arc::new(QueuedHotkeyPort::new());
        let queued = Arc::downgrade(&port);
        let (sent, received) = mpsc::channel();
        port.on_pending(move || {
            let queue = queued.upgrade().unwrap();
            let count = queue
                .queue
                .try_lock()
                .expect("command queue still locked")
                .pending
                .len();
            sent.send(count).unwrap();
        });
        port.set_enabled(false).unwrap();
        assert_eq!(received.try_recv().unwrap(), 1);
        port.shutdown();
        assert!(port.set_enabled(true).is_err());
        assert!(received.try_recv().is_err());
    }
}
