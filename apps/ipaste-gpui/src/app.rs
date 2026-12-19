//! GPUI 应用窗口路由与安全 Preview 启动组装（仅经 `AppBootstrap::start` 启动）。

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    px, size, App, AppContext as _, Bounds, TitlebarOptions, WindowBounds, WindowKind,
    WindowOptions,
};
use ipaste_core::credentials::InMemoryCredentialStore;
use ipaste_platform::instance::DefaultLegacyProcessProbe;
use ipaste_platform::ports::{
    NoopClipboardPort, NoopHotkeyPort, NoopPastePort, NoopScreenCapturePort, PlatformPorts,
};

use crate::bootstrap::AppBootstrap;
use crate::services::{AppContext, NativeAppConfig};
use crate::theme::{
    PANEL_DEFAULT_HEIGHT, PANEL_DEFAULT_WIDTH, PANEL_MIN_HEIGHT, PANEL_MIN_WIDTH,
    SETTINGS_DEFAULT_HEIGHT, SETTINGS_DEFAULT_WIDTH, VIEWER_DEFAULT_HEIGHT, VIEWER_DEFAULT_WIDTH,
};
use crate::windows::clip_viewer::ClipViewerWindow;
use crate::windows::main_panel::MainPanelWindow;
use crate::windows::settings::SettingsWindow;

/// 构造隔离 Preview 所需的全套安全空端口（绝不碰生产数据、keyring、剪贴板或热键）。
pub fn preview_safe_ports() -> PlatformPorts {
    PlatformPorts {
        credentials: Arc::new(InMemoryCredentialStore::new()),
        legacy_probe: Arc::new(DefaultLegacyProcessProbe),
        clipboard: Arc::new(NoopClipboardPort),
        paste: Arc::new(NoopPastePort),
        hotkeys: Arc::new(NoopHotkeyPort),
        screen_capture: Arc::new(NoopScreenCapturePort),
    }
}

/// 经 `AppBootstrap::start` 启动隔离 Preview 上下文。
pub fn start_preview_context(
    isolated_dir: PathBuf,
) -> Result<AppContext, ipaste_core::error::AppError> {
    let config = NativeAppConfig::preview_isolated(isolated_dir);
    AppBootstrap::start(config, preview_safe_ports())
}

pub fn open_main_panel_window(
    cx: &mut App,
    commands: Option<crate::services::AppCommands>,
    popup: bool,
    frameless: bool,
) {
    let bounds = Bounds::centered(
        None,
        size(px(PANEL_DEFAULT_WIDTH), px(PANEL_DEFAULT_HEIGHT)),
        cx,
    );
    let titlebar = if frameless {
        None
    } else {
        Some(TitlebarOptions {
            title: Some("iPaste (GPUI Preview)".into()),
            ..Default::default()
        })
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        kind: if popup {
            WindowKind::PopUp
        } else {
            WindowKind::Normal
        },
        titlebar,
        focus: true,
        show: true,
        is_movable: true,
        is_resizable: true,
        window_min_size: Some(size(px(PANEL_MIN_WIDTH), px(PANEL_MIN_HEIGHT))),
        ..Default::default()
    };

    let _ = cx.open_window(options, move |window, cx| {
        cx.new(|cx| MainPanelWindow::new(commands, window, cx))
    });
}

pub fn open_clip_viewer_window(cx: &mut App) {
    let bounds = Bounds::centered(
        None,
        size(px(VIEWER_DEFAULT_WIDTH), px(VIEWER_DEFAULT_HEIGHT)),
        cx,
    );
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        kind: WindowKind::Normal,
        titlebar: Some(TitlebarOptions {
            title: Some("iPaste Clip Viewer".into()),
            ..Default::default()
        }),
        focus: true,
        show: true,
        is_movable: true,
        is_resizable: true,
        ..Default::default()
    };
    let _ = cx.open_window(options, |window, cx| {
        cx.new(|cx| ClipViewerWindow::new(window, cx))
    });
}

pub fn open_settings_window(cx: &mut App) {
    let bounds = Bounds::centered(
        None,
        size(px(SETTINGS_DEFAULT_WIDTH), px(SETTINGS_DEFAULT_HEIGHT)),
        cx,
    );
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        kind: WindowKind::Normal,
        titlebar: Some(TitlebarOptions {
            title: Some("iPaste Settings".into()),
            ..Default::default()
        }),
        focus: true,
        show: true,
        is_movable: true,
        is_resizable: true,
        ..Default::default()
    };
    let _ = cx.open_window(options, |window, cx| {
        cx.new(|cx| SettingsWindow::new(window, cx))
    });
}
