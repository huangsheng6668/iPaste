//! 真实跨平台系统托盘图标与右键菜单宿主（内嵌图标零外部文件依赖，支持左键切换面板与右键菜单）。

use ipaste_core::error::AppError;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[cfg(target_os = "windows")]
const TRAY_ICON_PNG: &[u8] = include_bytes!("../../../assets/icons/tray-icon-windows.png");

#[cfg(not(target_os = "windows"))]
const TRAY_ICON_PNG: &[u8] = include_bytes!("../../../assets/icons/tray-icon.png");

/// 固定 Windows 托盘图标 GUID，确保跨版本覆盖升级后保留用户任务栏固定状态。
#[cfg(target_os = "windows")]
const WINDOWS_TRAY_GUID: u128 = 0x7a9e_4b21_8c34_4d1f_9b6a_11f2_0e3c_8a41;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ToggleMainPanel,
    ToggleCapture,
    OpenSettings,
    OpenLanSync,
    CheckUpdates,
    Quit,
}

impl TrayAction {
    fn label(self, zh: bool, paused: bool) -> &'static str {
        let (cn, en) = match self {
            Self::ToggleMainPanel => ("显示 / 隐藏主面板", "Show / Hide Panel"),
            Self::ToggleCapture if paused => ("恢复捕获", "Resume capture"),
            Self::ToggleCapture => ("暂停捕获", "Pause capture"),
            Self::OpenSettings => ("设置...", "Settings..."),
            Self::OpenLanSync => ("跨设备同步...", "Device Sync..."),
            Self::CheckUpdates => ("检查更新...", "Check for Updates..."),
            Self::Quit => ("退出 iPaste", "Quit iPaste"),
        };
        if zh {
            cn
        } else {
            en
        }
    }
}

pub struct NativeTrayHost {
    tray: TrayIcon,
    items: [(TrayAction, MenuItem); 6],
}

fn map_menu(bindings: &[(MenuId, TrayAction)], id: &MenuId) -> Option<TrayAction> {
    bindings
        .iter()
        .find(|(key, _)| key == id)
        .map(|(_, action)| *action)
}

impl NativeTrayHost {
    /// Install the process-wide handlers before building the first tray icon.
    /// Only plain actions cross threads. Menu items stay on the GPUI thread.
    pub fn new(
        zh: bool,
        send: impl Fn(TrayAction) + Send + Sync + 'static,
    ) -> Result<Self, AppError> {
        let icon = load_embedded_tray_icon()?;
        let items = [
            TrayAction::ToggleMainPanel,
            TrayAction::ToggleCapture,
            TrayAction::OpenSettings,
            TrayAction::OpenLanSync,
            TrayAction::CheckUpdates,
            TrayAction::Quit,
        ]
        .map(|action| (action, MenuItem::new(action.label(zh, false), true, None)));
        let menu = Menu::new();
        menu.append_items(&[
            &items[0].1,
            &items[1].1,
            &PredefinedMenuItem::separator(),
            &items[2].1,
            &items[3].1,
            &items[4].1,
            &PredefinedMenuItem::separator(),
            &items[5].1,
        ])
        .map_err(|e| AppError::internal(format!("构建系统托盘菜单失败：{e}")))?;

        let mut builder = TrayIconBuilder::new()
            .with_tooltip("iPaste")
            .with_icon(icon)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false);

        #[cfg(target_os = "macos")]
        {
            builder = builder.with_icon_as_template(true);
        }
        #[cfg(target_os = "windows")]
        {
            builder = builder.with_guid(WINDOWS_TRAY_GUID);
        }

        let sender = std::sync::Arc::new(send);
        let menu_sender = sender.clone();
        let bindings = items
            .each_ref()
            .map(|(action, item)| (item.id().clone(), *action));
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            if let Some(action) = map_menu(&bindings, &event.id) {
                menu_sender(action);
            }
        }));
        let id = builder.id().clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if event.id() == &id
                && matches!(
                    event,
                    TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    }
                )
            {
                sender(TrayAction::ToggleMainPanel);
            }
        }));

        let tray = builder
            .build()
            .map_err(|e| AppError::internal(format!("创建系统托盘图标失败：{e}")))?;
        Ok(Self { tray, items })
    }

    pub fn set_labels(&self, zh: bool, paused: bool) {
        for (action, item) in &self.items {
            item.set_text(action.label(zh, paused));
        }
    }

    pub fn set_status(&self, message: &str) {
        let _ = self.tray.set_tooltip(Some(message));
    }
}

fn load_embedded_tray_icon() -> Result<Icon, AppError> {
    let img = image::load_from_memory(TRAY_ICON_PNG)
        .map_err(|e| AppError::internal(format!("解码内嵌托盘图标失败：{e}")))?
        .to_rgba8();
    let (w, h) = img.dimensions();
    Icon::from_rgba(img.into_raw(), w, h)
        .map_err(|e| AppError::internal(format!("构造托盘图标失败：{e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_ids_do_not_depend_on_the_language_or_capture_state() {
        let id = MenuId::new("capture");
        let actions = [(id.clone(), TrayAction::ToggleCapture)];
        assert_eq!(map_menu(&actions, &id), Some(TrayAction::ToggleCapture));
        assert_eq!(map_menu(&actions, &MenuId::new("unknown")), None);
        assert_eq!(TrayAction::ToggleCapture.label(true, true), "恢复捕获");
        assert_eq!(
            TrayAction::ToggleCapture.label(false, false),
            "Pause capture"
        );
        assert_eq!(
            TrayAction::Quit.label(true, false),
            TrayAction::Quit.label(true, true)
        );
    }
}
