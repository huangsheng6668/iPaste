//! GPUI 应用窗口路由与安全 Preview 启动组装（仅经 `AppBootstrap::start` 启动）。

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    px, size, App, AppContext as _, Bounds, TitlebarOptions, WindowBounds, WindowKind,
    WindowOptions,
};
use ipaste_core::credentials::InMemoryCredentialStore;
use ipaste_core::model::PanelLayout;
use ipaste_platform::instance::DefaultLegacyProcessProbe;
use ipaste_platform::paths::PRODUCTION_BUNDLE_ID;
use ipaste_platform::ports::{
    NoopClipboardPort, NoopHotkeyPort, NoopPastePort, NoopScreenCapturePort, PlatformPorts,
};

use crate::bootstrap::AppBootstrap;
use crate::services::{AppCommands, AppContext, NativeAppConfig};
use crate::theme::{
    PANEL_DEFAULT_HEIGHT, PANEL_DEFAULT_WIDTH, PANEL_MIN_HEIGHT, PANEL_MIN_WIDTH, PANEL_SIDE_WIDTH,
    SETTINGS_DEFAULT_HEIGHT, SETTINGS_DEFAULT_WIDTH, VIEWER_DEFAULT_HEIGHT, VIEWER_DEFAULT_WIDTH,
};
use crate::viewer_state::{ViewerEvent, ViewerHandoff};
use crate::windows::clip_viewer::ClipViewerWindow;
use crate::windows::lan_sync::LanSyncWindow;
use crate::windows::main_panel::MainPanelWindow;
use crate::windows::settings::SettingsWindow;
use crate::windows::update_dialog::UpdateDialogWindow;

/// 启动目标窗口枚举（支持实机冒烟直接打开各辅助窗口）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InitialWindow {
    #[default]
    Main,
    Settings,
    Viewer,
    LanSync,
    Update,
}

/// 隔离 Preview CLI 启动参数。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LaunchOptions {
    pub data_dir: Option<PathBuf>,
    pub seed_demo: bool,
    pub popup: bool,
    pub frameless: bool,
    pub layout_override: Option<PanelLayout>,
    pub initial_window: InitialWindow,
    pub bench_ready_exit: bool,
}

impl LaunchOptions {
    pub fn parse<I, S>(args: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut opts = Self::default();
        let mut iter = args.into_iter().map(|s| s.as_ref().to_string());
        while let Some(arg) = iter.next() {
            if arg == "--popup" {
                opts.popup = true;
            } else if arg == "--frameless" {
                opts.frameless = true;
            } else if arg == "--seed-demo" {
                opts.seed_demo = true;
            } else if arg == "--bench-ready-exit" {
                opts.bench_ready_exit = true;
            } else if arg == "--data-dir" {
                let value = iter
                    .next()
                    .ok_or_else(|| "参数 --data-dir 缺少目录路径".to_string())?;
                opts.data_dir = Some(PathBuf::from(value));
            } else if let Some(value) = arg.strip_prefix("--data-dir=") {
                if value.trim().is_empty() {
                    return Err("参数 --data-dir= 不能为空".to_string());
                }
                opts.data_dir = Some(PathBuf::from(value));
            } else if arg == "--layout" {
                let value = iter
                    .next()
                    .ok_or_else(|| "参数 --layout 缺少值（top | side）".to_string())?;
                opts.layout_override = Some(parse_layout(&value)?);
            } else if let Some(value) = arg.strip_prefix("--layout=") {
                opts.layout_override = Some(parse_layout(value)?);
            } else if arg == "--window" {
                let value = iter.next().ok_or_else(|| {
                    "参数 --window 缺少值（main | settings | viewer | lan-sync | update）"
                        .to_string()
                })?;
                opts.initial_window = parse_window(&value)?;
            } else if let Some(value) = arg.strip_prefix("--window=") {
                opts.initial_window = parse_window(value)?;
            } else {
                return Err(format!("未知启动参数：{arg}"));
            }
        }
        Ok(opts)
    }

    pub fn usage() -> &'static str {
        "Usage: ipaste-gpui [--data-dir <isolated_dir>] [--seed-demo] [--popup] [--frameless] [--layout top|side] [--window main|settings|viewer|lan-sync|update] [--bench-ready-exit]"
    }
}

fn parse_layout(raw: &str) -> Result<PanelLayout, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "top" => Ok(PanelLayout::Top),
        "side" => Ok(PanelLayout::Side),
        other => Err(format!("无效 --layout 值：{other}（预期 top | side）")),
    }
}

fn parse_window(raw: &str) -> Result<InitialWindow, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "main" => Ok(InitialWindow::Main),
        "settings" => Ok(InitialWindow::Settings),
        "viewer" => Ok(InitialWindow::Viewer),
        "lan-sync" => Ok(InitialWindow::LanSync),
        "update" => Ok(InitialWindow::Update),
        other => Err(format!(
            "无效 --window 值：{other}（预期 main | settings | viewer | lan-sync | update）"
        )),
    }
}

fn normalize_for_guard(path: &Path) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut has_prefix = false;
    for component in path.components() {
        match component {
            Component::Prefix(p) => {
                has_prefix = true;
                let raw = p.as_os_str().to_string_lossy();
                let cleaned = if let Some(rest) = raw
                    .strip_prefix(r"\\?\UNC\")
                    .or_else(|| raw.strip_prefix(r"\\?\unc\"))
                {
                    format!("unc/{}", rest.replace('\\', "/"))
                } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
                    rest.replace('\\', "/")
                } else {
                    raw.replace('\\', "/")
                };
                if !cleaned.is_empty() {
                    parts.push(cleaned);
                }
            }
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => {
                if !(parts.is_empty() || parts.len() == 1 && has_prefix) {
                    parts.pop();
                }
            }
            Component::Normal(s) => {
                parts.push(s.to_string_lossy().to_string());
            }
        }
    }
    parts.join("/").to_ascii_lowercase()
}

fn path_starts_with_ci(candidate: &str, base: &str) -> bool {
    if base.is_empty() {
        return false;
    }
    candidate == base || candidate.starts_with(&format!("{base}/"))
}

/// 隔离 Preview 目录安全护栏：拒绝任何指向或位于生产 `com.ipaste.desktop` 数据目录下的路径。
pub fn assert_safe_isolated_data_dir(dir: &Path) -> Result<(), String> {
    if dir.as_os_str().is_empty() {
        return Err("隔离数据目录不能为空".to_string());
    }
    let resolved = std::fs::canonicalize(dir).unwrap_or_else(|_| {
        if dir.is_relative() {
            std::env::current_dir()
                .map(|cwd| cwd.join(dir))
                .unwrap_or_else(|_| dir.to_path_buf())
        } else {
            dir.to_path_buf()
        }
    });
    let norm_candidate = normalize_for_guard(&resolved);
    let temp_norm = normalize_for_guard(
        &std::fs::canonicalize(std::env::temp_dir()).unwrap_or_else(|_| std::env::temp_dir()),
    );
    let bundle_lower = PRODUCTION_BUNDLE_ID.to_ascii_lowercase();

    let mut forbidden_roots = Vec::new();
    for var in [
        "APPDATA",
        "LOCALAPPDATA",
        "XDG_DATA_HOME",
        "XDG_CONFIG_HOME",
    ] {
        if let Ok(val) = std::env::var(var) {
            if !val.trim().is_empty() {
                forbidden_roots.push(PathBuf::from(val).join(PRODUCTION_BUNDLE_ID));
            }
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        if !home.trim().is_empty() {
            let h = PathBuf::from(home);
            forbidden_roots.push(
                h.join("Library")
                    .join("Application Support")
                    .join(PRODUCTION_BUNDLE_ID),
            );
            forbidden_roots.push(h.join(".local").join("share").join(PRODUCTION_BUNDLE_ID));
            forbidden_roots.push(h.join(".config").join(PRODUCTION_BUNDLE_ID));
        }
    }

    for root in forbidden_roots {
        let canonical_root = std::fs::canonicalize(&root).unwrap_or(root);
        let root_norm = normalize_for_guard(&canonical_root);
        if path_starts_with_ci(&norm_candidate, &root_norm) {
            return Err(format!(
                "拒绝使用生产数据目录进行隔离 Preview：{}",
                dir.display()
            ));
        }
    }

    // 跨平台兜底：位于系统临时目录之外且包含 com.ipaste.desktop 组件的路径一律 fail closed。
    let under_temp = path_starts_with_ci(&norm_candidate, &temp_norm);
    let has_prod_component = norm_candidate.split('/').any(|seg| seg == bundle_lower);
    if !under_temp && has_prod_component {
        return Err(format!(
            "拒绝使用疑似生产身份目录进行隔离 Preview（请改用临时或测试夹具目录）：{}",
            dir.display()
        ));
    }

    Ok(())
}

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
    commands: Option<AppCommands>,
    popup: bool,
    frameless: bool,
) {
    open_main_panel_window_with_options(cx, commands, popup, frameless, None, None);
}

pub fn open_main_panel_window_with_options(
    cx: &mut App,
    commands: Option<AppCommands>,
    popup: bool,
    frameless: bool,
    layout_override: Option<PanelLayout>,
    bench_start: Option<Instant>,
) {
    let width = match layout_override {
        Some(PanelLayout::Side) => PANEL_SIDE_WIDTH,
        _ => PANEL_DEFAULT_WIDTH,
    };
    let bounds = Bounds::centered(None, size(px(width), px(PANEL_DEFAULT_HEIGHT)), cx);
    let titlebar = if frameless {
        None
    } else {
        Some(TitlebarOptions {
            title: Some(format!("iPaste GPUI v{}", env!("CARGO_PKG_VERSION")).into()),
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
        cx.new(|cx| {
            MainPanelWindow::new_with_options(commands, layout_override, bench_start, window, cx)
        })
    });
}

pub fn open_clip_viewer_window(cx: &mut App) {
    open_clip_viewer_window_for_item(cx, None, None);
}

pub fn open_clip_viewer_window_for_item(
    cx: &mut App,
    commands: Option<AppCommands>,
    handoff: Option<ViewerHandoff>,
) {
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
    if let Ok(handle) = cx.open_window(options, |window, cx| {
        cx.new(|cx| ClipViewerWindow::new(window, cx))
    }) {
        if let Some(handoff) = handoff {
            let req_id = handoff.request_id;
            let item_id = handoff.item_id.clone();
            let collection = handoff.collection;
            let _ = handle.update(cx, |view, _window, cx| {
                view.dispatch(ViewerEvent::Open(handoff), cx);
                if let Some(cmds) = commands {
                    let task = cmds.get_item(item_id, collection);
                    cx.spawn(async move |this, cx| {
                        let res = task.await;
                        let _ = this.update(cx, |view, cx| {
                            view.dispatch(
                                ViewerEvent::ItemLoaded {
                                    request_id: req_id,
                                    result: res,
                                },
                                cx,
                            );
                        });
                    })
                    .detach();
                }
            });
        }
    }
}

pub fn open_settings_window(cx: &mut App) {
    open_settings_window_with_commands(cx, None);
}

pub fn open_settings_window_with_commands(cx: &mut App, commands: Option<AppCommands>) {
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
    if let Ok(handle) = cx.open_window(options, |window, cx| {
        cx.new(|cx| SettingsWindow::new(window, cx))
    }) {
        if let Some(cmds) = commands {
            let _ = handle.update(cx, |_view, _window, cx| {
                let task = cmds.snapshot();
                cx.spawn(async move |this, cx| {
                    if let Ok(snap) = task.await {
                        let _ = this.update(cx, |view, cx| {
                            view.settings = snap.settings;
                            cx.notify();
                        });
                    }
                })
                .detach();
            });
        }
    }
}

pub fn open_lan_sync_window(cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(640.), px(560.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        kind: WindowKind::Normal,
        titlebar: Some(TitlebarOptions {
            title: Some("iPaste LAN Sync".into()),
            ..Default::default()
        }),
        focus: true,
        show: true,
        is_movable: true,
        is_resizable: true,
        ..Default::default()
    };
    let _ = cx.open_window(options, |window, cx| {
        cx.new(|cx| LanSyncWindow::new(window, cx))
    });
}

pub fn open_update_dialog_window(cx: &mut App) {
    let bounds = Bounds::centered(None, size(px(520.), px(380.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        kind: WindowKind::Normal,
        titlebar: Some(TitlebarOptions {
            title: Some("iPaste Updates".into()),
            ..Default::default()
        }),
        focus: true,
        show: true,
        is_movable: true,
        is_resizable: false,
        ..Default::default()
    };
    let _ = cx.open_window(options, |window, cx| {
        cx.new(|cx| UpdateDialogWindow::new(window, cx))
    });
}
