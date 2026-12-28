//! GPUI 应用窗口路由与安全 Preview 启动组装（仅经 `AppBootstrap::start` 启动）。

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    px, size, App, AppContext as _, Bounds, DisplayId, Pixels, TitlebarOptions, WindowBounds,
    WindowHandle, WindowKind, WindowOptions,
};
use ipaste_core::credentials::InMemoryCredentialStore;
use ipaste_core::model::{AppSettings, PanelLayout};
use ipaste_platform::credentials::SystemCredentialStore;
use ipaste_platform::instance::DefaultLegacyProcessProbe;
use ipaste_platform::native_capture::UnsupportedScreenshotPort;
#[cfg(target_os = "windows")]
use ipaste_platform::native_capture::XcapScreenshotPort;
use ipaste_platform::native_clipboard::NativeClipboardPort;
use ipaste_platform::native_hotkey::QueuedHotkeyPort;
use ipaste_platform::native_paste::NativePastePort;
use ipaste_platform::paths::{AppPaths, DataProfile, PRODUCTION_BUNDLE_ID};
use ipaste_platform::permissions::{NativePermissionPort, StaticPermissionPort};
use ipaste_platform::ports::{
    NoopClipboardPort, NoopHotkeyPort, NoopPastePort, NoopScreenCapturePort, PlatformPorts,
};

use crate::bootstrap::AppBootstrap;
use crate::services::{AppCommands, AppContext, NativeAppConfig};
use crate::theme::{
    PANEL_DEFAULT_HEIGHT, PANEL_DEFAULT_WIDTH, PANEL_MIN_HEIGHT, PANEL_MIN_WIDTH, PANEL_SIDE_WIDTH,
    SETTINGS_DEFAULT_HEIGHT, SETTINGS_DEFAULT_WIDTH, UPDATE_DIALOG_DEFAULT_HEIGHT,
    UPDATE_DIALOG_DEFAULT_WIDTH, VIEWER_DEFAULT_HEIGHT, VIEWER_DEFAULT_WIDTH,
};
use crate::viewer_state::{ViewerEvent, ViewerHandoff};
use crate::windows::clip_viewer::ClipViewerWindow;
use crate::windows::lan_sync::LanSyncWindow;
use crate::windows::main_panel::{MainPanelWindow, PanelBenchmark, PanelStartup};
use crate::windows::ocr_overlay::{OcrOverlayWindow, OverlayOutcomeSink};
use crate::windows::ocr_result::{
    OcrResultWindow, OCR_RESULT_DEFAULT_HEIGHT, OCR_RESULT_DEFAULT_WIDTH,
};
use crate::windows::settings::{SettingsSection, SettingsWindow};
use crate::windows::update_dialog::{BeforeInstallHook, UpdateDialogWindow};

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

/// CLI 启动参数（无隔离标志时默认启动生产模式，带 `--data-dir`/`--seed-demo`/`--preview`/`--bench-ready-exit`/`--bench-offscreen` 时走隔离 Preview）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LaunchOptions {
    pub data_dir: Option<PathBuf>,
    pub seed_demo: bool,
    pub preview: bool,
    pub popup: bool,
    pub background: bool,
    pub frameless: bool,
    pub layout_override: Option<PanelLayout>,
    pub initial_window: InitialWindow,
    pub bench_ready_exit: bool,
    pub bench_offscreen: bool,
    pub bench_reopen_count: u32,
    pub bench_reuse: bool,
    pub bench_interactions: bool,
}

impl LaunchOptions {
    pub fn is_isolated_preview(&self) -> bool {
        self.preview
            || self.data_dir.is_some()
            || self.seed_demo
            || self.bench_ready_exit
            || self.bench_offscreen
    }

    pub fn parse<I, S>(args: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut opts = Self::default();
        let mut iter = args.into_iter().map(|s| s.as_ref().to_string());
        while let Some(arg) = iter.next() {
            if arg == "--background" {
                opts.background = true;
            } else if arg == "--popup" {
                opts.popup = true;
            } else if arg == "--preview" {
                opts.preview = true;
            } else if arg == "--frameless" {
                opts.frameless = true;
            } else if arg == "--seed-demo" {
                opts.seed_demo = true;
            } else if arg == "--bench-ready-exit" {
                opts.bench_ready_exit = true;
            } else if arg == "--bench-offscreen" {
                opts.bench_offscreen = true;
            } else if arg == "--reuse" {
                opts.bench_reuse = true;
            } else if arg == "--interactions" {
                opts.bench_interactions = true;
            } else if arg == "--reopen" || arg == "--reopen-count" {
                if opts.bench_reopen_count != 0 {
                    return Err("不能重复指定重开次数".into());
                }
                opts.bench_reopen_count = if arg == "--reopen" {
                    1
                } else {
                    iter.next()
                        .and_then(|s| s.parse::<u32>().ok())
                        .filter(|n| (1..=2000).contains(n))
                        .ok_or("--reopen-count 需要 1 到 2000 之间的整数")?
                };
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
        if opts.bench_reuse && opts.bench_reopen_count == 0 {
            return Err("--reuse 需要 --bench-offscreen 和 --reopen 或 --reopen-count".into());
        }
        if opts.bench_interactions
            && (!opts.bench_offscreen
                || opts.bench_reopen_count > 0
                || opts.data_dir.is_none()
                || opts.seed_demo)
        {
            return Err("--interactions 需要 --bench-offscreen 和 --data-dir 指定的合成库，不能与 --reopen 或 --seed-demo 一起使用".into());
        }
        if opts.bench_reopen_count > 0 && !opts.bench_offscreen {
            return Err("--reopen 和 --reopen-count 仅可与 --bench-offscreen 一起使用".into());
        }
        if opts.bench_offscreen && opts.bench_ready_exit {
            return Err("一次只能选择一种首帧测试".into());
        }
        if (opts.bench_ready_exit || opts.bench_offscreen)
            && opts.initial_window != InitialWindow::Main
        {
            return Err("首帧测试仅支持 --window main".into());
        }
        Ok(opts)
    }

    pub fn usage() -> &'static str {
        "Usage: ipaste-gpui [--background] [--data-dir <isolated_dir>] [--seed-demo] [--popup] [--frameless] [--layout top|side] [--window main|settings|viewer|lan-sync|update] [--bench-ready-exit | --bench-offscreen [(--reopen | --reopen-count N) [--reuse] | --interactions]]"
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
        screenshot: Arc::new(UnsupportedScreenshotPort),
        permissions: Arc::new(StaticPermissionPort::default()),
    }
}

/// 经 `AppBootstrap::start` 启动隔离 Preview 上下文。
pub fn start_preview_context(
    isolated_dir: PathBuf,
) -> Result<AppContext, ipaste_core::error::AppError> {
    let config = NativeAppConfig::preview_isolated(isolated_dir);
    AppBootstrap::start(config, preview_safe_ports())
}

/// 生产抓屏端口：Windows 经 xcap 真实冻结显示器，其余平台尚未接线（显式返回不支持）。
#[cfg(target_os = "windows")]
fn production_screenshot_port() -> Arc<dyn ipaste_platform::capture::ScreenshotCapturePort> {
    Arc::new(XcapScreenshotPort)
}

#[cfg(not(target_os = "windows"))]
fn production_screenshot_port() -> Arc<dyn ipaste_platform::capture::ScreenshotCapturePort> {
    Arc::new(UnsupportedScreenshotPort)
}

/// 构造生产运行时真实原生平台端口（系统凭据库、真实剪贴板、真实粘贴与热键命令队列）。
pub fn production_ports() -> (PlatformPorts, Arc<QueuedHotkeyPort>) {
    let clipboard: Arc<dyn ipaste_platform::ports::ClipboardPort> =
        Arc::new(NativeClipboardPort::new());
    let paste = Arc::new(NativePastePort::new(Arc::clone(&clipboard)));
    let hotkeys = Arc::new(QueuedHotkeyPort::new());
    let ports = PlatformPorts {
        credentials: Arc::new(SystemCredentialStore::for_profile(&DataProfile::Production)),
        legacy_probe: Arc::new(DefaultLegacyProcessProbe),
        clipboard,
        paste,
        hotkeys: Arc::clone(&hotkeys) as Arc<dyn ipaste_platform::ports::HotkeyPort>,
        screen_capture: Arc::new(NoopScreenCapturePort),
        screenshot: production_screenshot_port(),
        permissions: Arc::new(NativePermissionPort),
    };
    (ports, hotkeys)
}

/// 经 `AppBootstrap::start` 启动正式生产上下文（继承或初始化 `com.ipaste.desktop` 数据目录与系统凭据库）。
pub fn start_production_context(
) -> Result<(AppContext, Arc<QueuedHotkeyPort>), ipaste_core::error::AppError> {
    let paths = AppPaths::for_profile(DataProfile::Production)?;
    if !paths.data_root.exists() {
        std::fs::create_dir_all(&paths.data_root).map_err(|e| {
            ipaste_core::error::AppError::path_resolution(format!(
                "创建生产数据目录失败：{} ({e})",
                paths.data_root.display()
            ))
        })?;
    }
    let config = NativeAppConfig::production();
    let (ports, hotkeys) = production_ports();
    let ctx = AppBootstrap::start_with_paths(config, paths, ports)?;
    Ok((ctx, hotkeys))
}

/// A tray click or global shortcut hides only a foreground panel. An inactive
/// panel retains its current query, selection and any unfinished category edit.
pub fn toggle_main_panel(
    cx: &mut App,
    current: Option<WindowHandle<MainPanelWindow>>,
    commands: &AppCommands,
    hook: Option<BeforeInstallHook>,
    opts: &LaunchOptions,
) -> Option<WindowHandle<MainPanelWindow>> {
    if let Some(handle) = current {
        match handle.update(cx, |panel, window, cx| {
            if panel.waiting_to_show() || window.is_window_active() {
                panel.dismiss(window, cx);
                false
            } else {
                panel.reactivate(window, cx);
                true
            }
        }) {
            Ok(false) => return None,
            Ok(true) => {
                cx.activate(true);
                return Some(handle);
            }
            Err(_) => {} // Esc, paste or the title bar already closed the panel.
        }
    }
    if let Some(reused) =
        crate::windows::main_panel::try_restore(cx, commands, hook.clone(), opts.layout_override)
    {
        return Some(reused);
    }
    let opened = open_main_panel_window_with_runtime(
        cx,
        Some(commands.for_panel()),
        true,
        hook,
        opts.popup,
        opts.frameless,
        opts.layout_override,
        None,
    );
    if opened.is_some() {
        cx.activate(true);
    }
    opened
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
    let _ = open_main_panel_window_with_runtime(
        cx,
        commands,
        false,
        None,
        popup,
        frameless,
        layout_override,
        bench_start.map(PanelBenchmark::Interactive),
    );
}

#[allow(clippy::too_many_arguments)]
pub fn open_main_panel_window_with_runtime(
    cx: &mut App,
    commands: Option<AppCommands>,
    is_production: bool,
    before_install_hook: Option<BeforeInstallHook>,
    popup: bool,
    frameless: bool,
    layout_override: Option<PanelLayout>,
    benchmark: Option<PanelBenchmark>,
) -> Option<WindowHandle<MainPanelWindow>> {
    let offscreen = matches!(
        benchmark,
        Some(PanelBenchmark::Offscreen { .. } | PanelBenchmark::Interactions)
    );
    let width = match layout_override {
        Some(PanelLayout::Side) => PANEL_SIDE_WIDTH,
        _ => PANEL_DEFAULT_WIDTH,
    };
    let bounds = Bounds::centered(None, size(px(width), px(PANEL_DEFAULT_HEIGHT)), cx);
    let titlebar = if frameless {
        None
    } else {
        Some(TitlebarOptions {
            title: Some(format!("iPaste v{}", env!("CARGO_PKG_VERSION")).into()),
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
        focus: !offscreen,
        show: !offscreen,
        is_movable: true,
        is_resizable: true,
        window_min_size: Some(size(px(PANEL_MIN_WIDTH), px(PANEL_MIN_HEIGHT))),
        ..Default::default()
    };

    // 在 GPUI 创建原生窗口和渲染器期间，后台队列已经可以读取首批记录。
    let startup = commands.map(PanelStartup::start);
    cx.open_window(options, move |window, cx| {
        cx.new(|cx| {
            MainPanelWindow::from_startup(
                startup,
                is_production,
                before_install_hook,
                layout_override,
                benchmark,
                window,
                cx,
            )
        })
    })
    .inspect_err(|err| eprintln!("无法创建主面板窗口：{err:#}"))
    .ok()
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
    let viewer_cmds = commands.clone();
    if let Ok(handle) = cx.open_window(options, move |window, cx| {
        cx.new(|cx| ClipViewerWindow::new_with_commands(viewer_cmds, window, cx))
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

/// Keep drafts and background subscriptions on a single window per tool.
/// Viewers and OCR results are intentionally scoped to individual items.
fn activate_existing<V: gpui::Render + 'static>(cx: &mut App) -> Option<WindowHandle<V>> {
    cx.windows()
        .into_iter()
        .filter_map(|h| h.downcast::<V>())
        .find(|h| {
            h.update(cx, |_, window, _| window.activate_window())
                .is_ok()
        })
}

pub fn open_settings_window(cx: &mut App) {
    open_settings_window_with_commands(cx, None);
}

pub fn open_settings_window_with_commands(cx: &mut App, commands: Option<AppCommands>) {
    open_settings_window_with_runtime(cx, commands, None);
}

pub fn open_settings_window_with_runtime(
    cx: &mut App,
    commands: Option<AppCommands>,
    before_install_hook: Option<BeforeInstallHook>,
) {
    let _ = show_settings(cx, commands, before_install_hook, None);
}

/// Explicit navigation (e.g. missing OCR models) may request a specific section.
pub fn open_settings_window_at(
    cx: &mut App,
    commands: Option<AppCommands>,
    before_install_hook: Option<BeforeInstallHook>,
    section: SettingsSection,
) -> Option<WindowHandle<SettingsWindow>> {
    show_settings(cx, commands, before_install_hook, Some(section))
}

fn show_settings(
    cx: &mut App,
    commands: Option<AppCommands>,
    before_install_hook: Option<BeforeInstallHook>,
    section: Option<SettingsSection>,
) -> Option<WindowHandle<SettingsWindow>> {
    if let Some(handle) = activate_existing::<SettingsWindow>(cx) {
        if let Some(section) = section {
            let _ = handle.update(cx, |view, _, cx| {
                if view.active_section != section {
                    view.select_section(section, cx);
                }
            });
        }
        return Some(handle);
    }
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
    let handle = cx
        .open_window(options, |window, cx| {
            cx.new(|cx| SettingsWindow::new(window, cx))
        })
        .ok()?;
    let _ = handle.update(cx, |view, window, cx| {
        view.set_runtime_handles(commands, before_install_hook);
        view.start_runtime_bootstrap(window, cx);
        if let Some(section) = section {
            view.select_section(section, cx);
        }
    });
    Some(handle)
}

pub fn open_lan_sync_window(cx: &mut App, commands: Option<AppCommands>) {
    if activate_existing::<LanSyncWindow>(cx).is_some() {
        return;
    }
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
        cx.new(|cx| LanSyncWindow::with_commands(commands, window, cx))
    });
}

pub fn open_update_dialog_window(cx: &mut App) {
    open_update_dialog_window_with_hook(cx, None);
}

pub fn open_update_dialog_window_with_hook(
    cx: &mut App,
    before_install_hook: Option<BeforeInstallHook>,
) {
    if activate_existing::<UpdateDialogWindow>(cx).is_some() {
        return;
    }
    let bounds = Bounds::centered(
        None,
        size(
            px(UPDATE_DIALOG_DEFAULT_WIDTH),
            px(UPDATE_DIALOG_DEFAULT_HEIGHT),
        ),
        cx,
    );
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
    let _ = cx.open_window(options, move |_window, cx| {
        cx.new(|_cx| UpdateDialogWindow::new_with_hook(before_install_hook.clone()))
    });
}

/// 打开截图 OCR 结果窗（640×520，可调整大小、可移动，标题栏 "iPaste OCR"）。
///
/// 本函数只负责开窗：不启动任何识别。调用方拿到句柄后调用
/// `handle.update(cx, |view, _window, cx| view.start_for_screenshot(png, cx))`
/// 开始识别。返回 `None` 表示窗口创建失败。
pub fn open_ocr_result_window(
    cx: &mut App,
    commands: AppCommands,
    settings: AppSettings,
    before_install_hook: Option<BeforeInstallHook>,
) -> Option<WindowHandle<OcrResultWindow>> {
    let bounds = Bounds::centered(
        None,
        size(px(OCR_RESULT_DEFAULT_WIDTH), px(OCR_RESULT_DEFAULT_HEIGHT)),
        cx,
    );
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        kind: WindowKind::Normal,
        titlebar: Some(TitlebarOptions {
            title: Some("iPaste OCR".into()),
            ..Default::default()
        }),
        focus: true,
        show: true,
        is_movable: true,
        is_resizable: true,
        ..Default::default()
    };
    let handle = cx
        .open_window(options, move |window, cx| {
            cx.new(|cx| {
                OcrResultWindow::new_with_runtime(
                    commands,
                    settings,
                    before_install_hook,
                    window,
                    cx,
                )
            })
        })
        .ok()?;
    // 按键只送达已聚焦元素：聚焦根视图，Esc 与 Tab 才能到达结果窗
    let _ = handle.update(cx, |view, window, _cx| view.focus_root(window));
    Some(handle)
}

pub(crate) fn overlay_options(
    bounds: Bounds<Pixels>,
    display_id: Option<DisplayId>,
) -> WindowOptions {
    // Windows uses the primary monitor to validate the initial bounds unless
    // the monitor id is explicitly passed to the platform window constructor.
    WindowOptions {
        display_id,
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        kind: WindowKind::PopUp,
        titlebar: None,
        focus: true,
        show: true,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        ..Default::default()
    }
}

/// 打开一扇全屏截图遮罩窗（每个显示器一扇，显示冻结帧并接收拖拽选区）。
///
/// `bounds` 为该显示器的逻辑窗口边界；`display_id` 记录在窗口的 `display_id` 字段上，
/// 调用方可据此（或在 sink 闭包中捕获）区分多显示器结果。返回 `None` 表示窗口创建失败。
///
/// 注意：遮罩窗不会自行关闭，调用方需在收到 `OverlayOutcome` 后调用
/// `handle.update(cx, |_, window, _| window.remove_window())` 关闭对应窗口。
pub fn open_overlay_window(
    cx: &mut App,
    bounds: Bounds<Pixels>,
    display_id: Option<DisplayId>,
    frame: Option<std::sync::Arc<gpui::RenderImage>>,
    sink: OverlayOutcomeSink,
) -> Option<WindowHandle<OcrOverlayWindow>> {
    // GPUI 0.2.2 indexes the live monitor list by id on Windows.
    if let Some(id) = display_id {
        if cx.find_display(id)?.bounds() != bounds {
            return None;
        }
    }
    let options = overlay_options(bounds, display_id);
    let Ok(handle) = cx.open_window(options, move |window, cx| {
        cx.new(|cx| OcrOverlayWindow::new(frame, Some(sink), window, cx))
    }) else {
        return None;
    };
    // 记录显示器归属，调用方可通过 `view.display_id` 判断结果对应哪块屏幕。
    handle
        .update(cx, |view, _, _| view.display_id = display_id)
        .ok()?;
    Some(handle)
}

#[cfg(test)]
#[gpui::test]
fn overlay_options_bind_the_display_before_window_creation(cx: &mut gpui::TestAppContext) {
    cx.update(|app| {
        let id = app.displays()[0].id();
        let bounds = Bounds::new(
            gpui::point(px(-2048.), px(-96.)),
            size(px(2048.), px(1152.)),
        );
        let options = overlay_options(bounds, Some(id));
        assert_eq!(options.display_id, Some(id));
        assert_eq!(options.window_bounds.unwrap().get_bounds(), bounds);
    });
}
