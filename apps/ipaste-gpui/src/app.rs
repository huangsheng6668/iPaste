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
use crate::events::EventBus;
use crate::services::{AppCommands, AppContext, NativeAppConfig};
use crate::theme::{
    PANEL_DEFAULT_HEIGHT, PANEL_DEFAULT_WIDTH, PANEL_MIN_HEIGHT, PANEL_MIN_WIDTH, PANEL_SIDE_WIDTH,
    SETTINGS_DEFAULT_HEIGHT, SETTINGS_DEFAULT_WIDTH, UPDATE_DIALOG_DEFAULT_HEIGHT,
    UPDATE_DIALOG_DEFAULT_WIDTH, VIEWER_DEFAULT_HEIGHT, VIEWER_DEFAULT_WIDTH,
};
use crate::viewer_state::{ViewerEvent, ViewerHandoff};
use crate::windows::clip_viewer::ClipViewerWindow;
use crate::windows::lan_sync::LanSyncWindow;
use crate::windows::main_panel::MainPanelWindow;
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

/// CLI 启动参数（无隔离标志时默认启动生产模式，带 `--data-dir`/`--seed-demo`/`--preview`/`--bench-ready-exit` 时走隔离 Preview）。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LaunchOptions {
    pub data_dir: Option<PathBuf>,
    pub seed_demo: bool,
    pub preview: bool,
    pub popup: bool,
    pub frameless: bool,
    pub layout_override: Option<PanelLayout>,
    pub initial_window: InitialWindow,
    pub bench_ready_exit: bool,
}

impl LaunchOptions {
    pub fn is_isolated_preview(&self) -> bool {
        self.preview || self.data_dir.is_some() || self.seed_demo || self.bench_ready_exit
    }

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
            } else if arg == "--preview" {
                opts.preview = true;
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
        None,
        false,
        None,
        popup,
        frameless,
        layout_override,
        bench_start,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn open_main_panel_window_with_runtime(
    cx: &mut App,
    commands: Option<AppCommands>,
    events: Option<EventBus>,
    is_production: bool,
    before_install_hook: Option<BeforeInstallHook>,
    popup: bool,
    frameless: bool,
    layout_override: Option<PanelLayout>,
    bench_start: Option<Instant>,
) -> Option<WindowHandle<MainPanelWindow>> {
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
        focus: true,
        show: true,
        is_movable: true,
        is_resizable: true,
        window_min_size: Some(size(px(PANEL_MIN_WIDTH), px(PANEL_MIN_HEIGHT))),
        ..Default::default()
    };

    cx.open_window(options, move |window, cx| {
        cx.new(|cx| {
            MainPanelWindow::new_with_runtime(
                commands,
                events,
                is_production,
                before_install_hook,
                layout_override,
                bench_start,
                window,
                cx,
            )
        })
    })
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
        let _ = handle.update(cx, |view, window, cx| {
            view.set_runtime_handles(commands, before_install_hook);
            view.start_runtime_bootstrap(window, cx);
        });
    }
}

/// 打开设置窗口并切换到指定分区；返回设置窗口句柄（创建失败时为 `None`）。
pub fn open_settings_window_at(
    cx: &mut App,
    commands: Option<AppCommands>,
    before_install_hook: Option<BeforeInstallHook>,
    section: SettingsSection,
) -> Option<WindowHandle<SettingsWindow>> {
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
        view.select_section(section, cx);
    });
    Some(handle)
}

pub fn open_lan_sync_window(cx: &mut App, commands: Option<AppCommands>) {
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
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        kind: WindowKind::PopUp,
        titlebar: None,
        focus: true,
        show: true,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        ..Default::default()
    };
    let Ok(handle) = cx.open_window(options, move |window, cx| {
        cx.new(|cx| OcrOverlayWindow::new(frame, Some(sink), window, cx))
    }) else {
        return None;
    };
    // 记录显示器归属，调用方可通过 `view.display_id` 判断结果对应哪块屏幕。
    let _ = handle.update(cx, |view, window, cx| {
        view.display_id = display_id;
        make_overlay_topmost(window, cx);
    });
    Some(handle)
}

/// 是否运行在 gpui 测试平台上（没有真实平台窗口，窗口句柄不可用）。
///
/// 与 gpui 自己识别测试平台的方式相同：查询执行器的测试分发器。用于避免在测试里
/// 对没有原生句柄的窗口调用 `window_handle()`——那会直接 panic 而不是返回错误。
#[cfg(all(target_os = "windows", any(test, feature = "test-support")))]
fn is_test_platform(cx: &App) -> bool {
    cx.background_executor().dispatcher.as_test().is_some()
}

/// Windows：把刚创建的遮罩窗置顶（`HWND_TOPMOST`），其他平台暂不做额外处理。
///
/// 测试平台上没有真实窗口句柄，直接跳过。
#[cfg(target_os = "windows")]
fn make_overlay_topmost(window: &gpui::Window, cx: &App) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    };

    #[cfg(any(test, feature = "test-support"))]
    {
        if is_test_platform(cx) {
            return;
        }
    }
    #[cfg(not(any(test, feature = "test-support")))]
    let _ = cx;
    let Ok(raw) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(handle) = raw.as_raw() else {
        return;
    };
    // SAFETY：`handle.hwnd` 来自刚创建且仍存活的本进程窗口；仅调整 Z 序，不改变尺寸/位置/激活状态。
    let ok = unsafe {
        SetWindowPos(
            handle.hwnd.get() as windows_sys::Win32::Foundation::HWND,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        )
    };
    if ok == 0 {
        // 置顶失败不影响选区功能，遮罩仍为普通弹出窗（仅可能被其他窗口遮挡）。
        eprintln!("截图遮罩置顶失败");
    }
}

/// 非 Windows 平台：遮罩窗不额外置顶。
#[cfg(not(target_os = "windows"))]
fn make_overlay_topmost(_window: &gpui::Window, _cx: &App) {}
