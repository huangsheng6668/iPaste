//! 真实跨平台系统托盘图标与右键菜单宿主（内嵌图标零外部文件依赖，支持左键切换面板与右键菜单）。

use ipaste_core::error::AppError;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[cfg(target_os = "windows")]
const TRAY_ICON_PNG: &[u8] = include_bytes!("../../../src-tauri/icons/tray-icon-windows.png");

#[cfg(not(target_os = "windows"))]
const TRAY_ICON_PNG: &[u8] = include_bytes!("../../../src-tauri/icons/tray-icon.png");

/// 固定 Windows 托盘图标 GUID，确保跨版本覆盖升级后保留用户任务栏固定状态。
#[cfg(target_os = "windows")]
const WINDOWS_TRAY_GUID: u128 = 0x7a9e_4b21_8c34_4d1f_9b6a_11f2_0e3c_8a41;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ToggleMainPanel,
    OpenSettings,
    OpenLanSync,
    CheckUpdates,
    Quit,
}

pub struct NativeTrayHost {
    _tray: TrayIcon,
    id_toggle: MenuId,
    id_settings: MenuId,
    id_lan_sync: MenuId,
    id_updates: MenuId,
    id_quit: MenuId,
}

impl NativeTrayHost {
    pub fn new(zh: bool) -> Result<Self, AppError> {
        let icon = load_embedded_tray_icon()?;

        let item_toggle = MenuItem::new(
            if zh {
                "显示 / 隐藏主面板"
            } else {
                "Show / Hide Panel"
            },
            true,
            None,
        );
        let item_settings = MenuItem::new(if zh { "设置..." } else { "Settings..." }, true, None);
        let item_lan_sync = MenuItem::new(
            if zh {
                "跨设备同步..."
            } else {
                "Device Sync..."
            },
            true,
            None,
        );
        let item_updates = MenuItem::new(
            if zh {
                "检查更新..."
            } else {
                "Check for Updates..."
            },
            true,
            None,
        );
        let item_quit = MenuItem::new(if zh { "退出 iPaste" } else { "Quit iPaste" }, true, None);

        let id_toggle = item_toggle.id().clone();
        let id_settings = item_settings.id().clone();
        let id_lan_sync = item_lan_sync.id().clone();
        let id_updates = item_updates.id().clone();
        let id_quit = item_quit.id().clone();

        let menu = Menu::new();
        menu.append_items(&[
            &item_toggle,
            &PredefinedMenuItem::separator(),
            &item_settings,
            &item_lan_sync,
            &item_updates,
            &PredefinedMenuItem::separator(),
            &item_quit,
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

        let tray = builder
            .build()
            .map_err(|e| AppError::internal(format!("创建系统托盘图标失败：{e}")))?;

        Ok(Self {
            _tray: tray,
            id_toggle,
            id_settings,
            id_lan_sync,
            id_updates,
            id_quit,
        })
    }

    /// 非阻塞拉取系统托盘点击与右键菜单动作。
    pub fn poll_actions(&self) -> Vec<TrayAction> {
        let mut actions = Vec::new();
        while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = ev
            {
                actions.push(TrayAction::ToggleMainPanel);
            }
        }
        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            if ev.id == self.id_toggle {
                actions.push(TrayAction::ToggleMainPanel);
            } else if ev.id == self.id_settings {
                actions.push(TrayAction::OpenSettings);
            } else if ev.id == self.id_lan_sync {
                actions.push(TrayAction::OpenLanSync);
            } else if ev.id == self.id_updates {
                actions.push(TrayAction::CheckUpdates);
            } else if ev.id == self.id_quit {
                actions.push(TrayAction::Quit);
            }
        }
        actions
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
