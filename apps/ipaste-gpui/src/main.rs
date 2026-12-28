//! iPaste 原生 GPUI 桌面入口：
//! - 正常安装启动默认进入生产模式（继承 `com.ipaste.desktop` 数据目录与 `iPaste` 系统凭据、
//!   后台剪贴板轮询、系统托盘常驻、全局热键唤起与应用内签名更新）；
//! - 传入 `--data-dir` / `--seed-demo` / `--preview` / `--bench-ready-exit` / `--bench-offscreen` 时自动进入隔离安全 Preview 模式，
//!   绝不触碰生产数据、系统凭据、剪贴板、热键或托盘。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::cell::{Cell, RefCell};
use std::future::{poll_fn, Future};
use std::pin::pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::task::Poll;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};

use gpui::{App, AppContext, Application, WindowHandle};
use ipaste_core::events::AppEvent;
use ipaste_core::model::{AppSettings, Language};
use ipaste_core::util::{DEFAULT_OCR_SHORTCUT, DEFAULT_SHORTCUT};
use ipaste_gpui::app::{
    assert_safe_isolated_data_dir, open_clip_viewer_window_for_item, open_lan_sync_window,
    open_main_panel_window_with_runtime, open_ocr_result_window,
    open_settings_window_with_commands, open_settings_window_with_runtime,
    open_update_dialog_window, open_update_dialog_window_with_hook, start_preview_context,
    start_production_context, toggle_main_panel, InitialWindow, LaunchOptions,
};
use ipaste_gpui::assets::IpasteAssets;
use ipaste_gpui::bind_keys;
use ipaste_gpui::screenshot_ocr::trigger_screenshot_ocr;
use ipaste_gpui::windows::keep_alive::{ensure_tray_keep_alive_window, should_exit_without_tray};
use ipaste_gpui::windows::main_panel::{MainPanelWindow, PanelBenchmark};
use ipaste_gpui::windows::update_dialog::BeforeInstallHook;
use ipaste_platform::native_hotkey::{HotkeyAction, HotkeyCommand, NativeHotkeyHost};
use ipaste_platform::native_tray::{NativeTrayHost, TrayAction};

mod interaction_bench;

fn main() {
    let opts = match LaunchOptions::parse(std::env::args().skip(1)) {
        Ok(opts) => opts,
        Err(err) => {
            eprintln!("{err}\n{}", LaunchOptions::usage());
            std::process::exit(2);
        }
    };

    if opts.is_isolated_preview() {
        run_isolated_preview(opts);
    } else {
        run_production(opts);
    }
}

/// Windows 可以在创建渲染器时打开存储。GPUI 初始化始终留在主线程，
/// 只有两个步骤都成功后，调用方才会进入消息循环并打开窗口或注册系统入口。
fn initialize<T: Send, E: Send, UI>(
    services: impl FnOnce() -> Result<T, E> + Send,
    ui: impl FnOnce() -> UI,
) -> Result<(T, Instant, UI), E> {
    #[cfg(windows)]
    {
        std::thread::scope(|scope| {
            let worker = scope.spawn(move || services().map(|ctx| (ctx, Instant::now())));
            let application = ui();
            let (ctx, ready) = worker
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic))?;
            Ok((ctx, ready, application))
        })
    }
    #[cfg(not(windows))]
    {
        let ctx = services()?;
        Ok((ctx, Instant::now(), ui()))
    }
}

fn gpui_application() -> Application {
    Application::new().with_assets(IpasteAssets)
}

fn run_isolated_preview(opts: LaunchOptions) {
    let data_dir = opts
        .data_dir
        .clone()
        .unwrap_or_else(|| std::env::temp_dir().join("ipaste-gpui-preview-runtime"));
    if let Err(err) = assert_safe_isolated_data_dir(&data_dir) {
        eprintln!("{err}");
        std::process::exit(2);
    }

    let start_instant = Instant::now();
    let (app_ctx, context_ready, application) = initialize(
        || {
            let app_ctx = start_preview_context(data_dir)?;
            if opts.seed_demo {
                if let Err(err) = app_ctx.commands().seed_demo_if_empty().recv() {
                    eprintln!("写入演示数据失败：{err}");
                }
            }
            Ok::<_, ipaste_core::error::AppError>(app_ctx)
        },
        gpui_application,
    )
    .unwrap_or_else(|err| {
        eprintln!("启动隔离 Preview 失败：{err}");
        std::process::exit(1);
    });
    let commands = app_ctx.commands();
    let failed = Rc::new(Cell::new(false));
    let preview_failed = Rc::clone(&failed);
    application.run(move |cx: &mut App| {
        let gpui_ready = Instant::now();
        bind_keys(cx);
        let shutdown_ctx = Rc::new(app_ctx);
        let on_close_ctx = Rc::clone(&shutdown_ctx);
        let on_quit_ctx = Rc::clone(&shutdown_ctx);
        // 保留与托盘模式相同的 Windows 消息循环，关闭首个面板后再创建一个全新面板。
        if opts.bench_reopen_count > 0 && !ensure_tray_keep_alive_window(cx) {
            preview_failed.set(true);
            eprintln!("无法创建离屏保活窗口");
            cx.quit();
            return;
        }
        let mut remaining = if opts.bench_reuse {
            0
        } else {
            opts.bench_reopen_count
        };
        let reopen_commands = commands.clone();
        let reopen_failed = Rc::clone(&preview_failed);
        cx.on_window_closed(move |cx| {
            if !should_exit_without_tray(cx, false) {
                return;
            }
            if remaining > 0 {
                remaining -= 1;
                let commands = reopen_commands.clone();
                let reopen_failed = Rc::clone(&reopen_failed);
                let reopen = move |cx: &mut App| {
                    let start = Instant::now();
                    let benchmark = PanelBenchmark::Offscreen {
                        started: start,
                        context_ready: start,
                        gpui_ready: start,
                        reopened: true,
                        reused: false,
                        reuse_left: 0,
                    };
                    if open_main_panel_window_with_runtime(
                        cx,
                        Some(commands.for_panel()),
                        false,
                        None,
                        opts.popup,
                        opts.frameless,
                        opts.layout_override,
                        Some(benchmark),
                    )
                    .is_none()
                    {
                        reopen_failed.set(true);
                        cx.quit();
                    }
                };
                // The close observer runs before Window::drop. On Windows that
                // drop schedules native destruction on the foreground executor.
                // Defer first, then queue behind it so a synchronous first frame
                // cannot start the next window within the same effect cycle.
                cx.defer(move |cx| {
                    cx.spawn(async move |cx| {
                        let _ = cx.update(reopen);
                    })
                    .detach();
                });
            } else {
                on_close_ctx.shutdown();
                cx.quit();
            }
        })
        .detach();
        cx.on_app_quit(move |_cx| {
            let ctx = Rc::clone(&on_quit_ctx);
            async move {
                ctx.shutdown();
            }
        })
        .detach();

        let benchmark = if opts.bench_interactions {
            Some(PanelBenchmark::Interactions)
        } else if opts.bench_offscreen {
            Some(PanelBenchmark::Offscreen {
                started: start_instant,
                context_ready,
                gpui_ready,
                reopened: false,
                reused: false,
                reuse_left: if opts.bench_reuse {
                    opts.bench_reopen_count
                } else {
                    0
                },
            })
        } else if opts.bench_ready_exit {
            Some(PanelBenchmark::Interactive(start_instant))
        } else {
            None
        };
        match opts.initial_window {
            InitialWindow::Main => {
                let panel = open_main_panel_window_with_runtime(
                    cx,
                    Some(commands),
                    false,
                    None,
                    opts.popup,
                    opts.frameless,
                    opts.layout_override,
                    benchmark,
                );
                let Some(panel) = panel else {
                    preview_failed.set(true);
                    cx.quit();
                    return;
                };
                if opts.bench_interactions {
                    interaction_bench::attach(panel, Rc::clone(&preview_failed), cx);
                }
            }
            InitialWindow::Settings => open_settings_window_with_commands(cx, Some(commands)),
            InitialWindow::Viewer => open_clip_viewer_window_for_item(cx, Some(commands), None),
            InitialWindow::LanSync => open_lan_sync_window(cx, None),
            InitialWindow::Update => open_update_dialog_window(cx),
        }
        if benchmark.is_some() {
            let timeout = if opts.bench_interactions {
                90
            } else {
                10 + u64::from(opts.bench_reopen_count.saturating_sub(1))
            };
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(Duration::from_secs(timeout))
                    .await;
                let _ = cx.update(|cx| {
                    preview_failed.set(true);
                    eprintln!(
                        "主面板基准测试超时。没有可见桌面时请使用 --bench-offscreen 测试离屏绘制。"
                    );
                    cx.quit();
                });
            })
            .detach();
        }
        if !opts.bench_offscreen {
            cx.activate(true);
        }
    });
    if failed.get() {
        std::process::exit(1);
    }
}

/// 快照读取失败时的兜底设置（与设置窗默认脱敏设置一致，仅用于让 UI 仍能启动）。
fn fallback_app_settings() -> AppSettings {
    ipaste_gpui::windows::settings::default_masked_settings()
}

// The timer is only a safety net. Without a tray the pump still checks promptly
// whether closing the final window (outside a screenshot) should quit the app.
fn pump_interval(has_tray: bool) -> Duration {
    if has_tray {
        Duration::from_secs(1)
    } else {
        Duration::from_millis(50)
    }
}

fn tray_channel(
    wakeup: Arc<tokio::sync::Notify>,
) -> (
    impl Fn(TrayAction) + Send + Sync,
    UnboundedReceiver<TrayAction>,
) {
    let (tx, actions) = unbounded_channel();
    (
        move |action| {
            if tx.send(action).is_ok() {
                wakeup.notify_one();
            }
        },
        actions,
    )
}

// A press that woke the pump can precede both pause and resume in the same
// drain. Discard it and queued recording keys before re-registering shortcuts.
fn discard_recording_presses(first: &mut Option<u32>, presses: &mut UnboundedReceiver<u32>) {
    *first = None;
    while presses.try_recv().is_ok() {}
}

async fn wait_for_work(
    presses: &mut UnboundedReceiver<u32>,
    signal: &tokio::sync::Notify,
    tick: impl Future<Output = ()>,
) -> Option<u32> {
    let mut tick = pin!(tick);
    let mut notified = pin!(signal.notified());
    poll_fn(|cx| {
        if let Poll::Ready(Some(id)) = presses.poll_recv(cx) {
            return Poll::Ready(Some(id));
        }
        // A closed hotkey stream must not cause a busy loop.
        if notified.as_mut().poll(cx).is_ready() {
            return Poll::Ready(None);
        }
        tick.as_mut().poll(cx).map(|_| None)
    })
    .await
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Notice {
    NoTray,
    Hotkey,
    PasteCancelled,
    PasteFallback,
    PasteFailed,
    CaptureFailed,
}

impl Notice {
    fn message(self, zh: bool) -> &'static str {
        let (cn, en) = match self {
            Self::NoTray => (
                "系统托盘不可用，关闭所有窗口将退出 iPaste",
                "Tray unavailable. Closing all windows will quit iPaste.",
            ),
            Self::Hotkey => (
                "全局快捷键注册失败，请在设置中更换组合键",
                "Global shortcut unavailable. Change it in Settings.",
            ),
            Self::PasteCancelled => (
                "粘贴请求已失效，剪贴板内容未改动",
                "Paste cancelled. The clipboard was left unchanged.",
            ),
            Self::PasteFallback => (
                "未能自动粘贴，请先检查剪贴板内容和目标窗口",
                "Automatic paste failed. Check the clipboard and target window.",
            ),
            Self::PasteFailed => (
                "剪贴板写入失败，未粘贴",
                "Clipboard write failed. Nothing was pasted.",
            ),
            Self::CaptureFailed => (
                "剪贴板捕获或追加写回失败",
                "Clipboard capture or append failed.",
            ),
        };
        if zh {
            cn
        } else {
            en
        }
    }

    fn observe(pending: &mut Option<Self>, event: &AppEvent) {
        match event {
            AppEvent::PasteCompleted { result, .. } if result.pasted_to_target => {
                if matches!(
                    pending,
                    Some(Self::PasteFailed | Self::PasteFallback | Self::PasteCancelled)
                ) {
                    *pending = None;
                }
            }
            AppEvent::PasteCompleted { result, .. } => {
                *pending = Some(if result.copied_to_clipboard {
                    Self::PasteFallback
                } else {
                    Self::PasteCancelled
                });
            }
            AppEvent::ErrorRaised { code, .. } if code == "paste_failed" => {
                *pending = Some(Self::PasteFailed)
            }
            AppEvent::ErrorRaised { code, .. } if code == "capture_failed" => {
                *pending = Some(Self::CaptureFailed)
            }
            _ => {}
        }
    }
}

fn run_production(opts: LaunchOptions) {
    let ((app_ctx, hotkey_queue), _, application) =
        match initialize(start_production_context, gpui_application) {
            Ok(pair) => pair,
            Err(err) => {
                eprintln!("启动 iPaste 失败：{err}");
                std::process::exit(1);
            }
        };

    let app_ctx = Arc::new(app_ctx);
    let commands = app_ctx.commands();
    let events = app_ctx.subscribe();

    // 预读用户保存的快捷键、语言偏好与完整设置（截图流程要用 ocr_mode / ocr_engine）
    let (main_shortcut, ocr_shortcut, zh, initial_settings) = match commands.settings().recv() {
        Ok(settings) => (
            settings.shortcut.clone(),
            settings.ocr_shortcut.clone(),
            matches!(settings.language, Language::System | Language::ZhCn),
            settings,
        ),
        Err(_) => (
            DEFAULT_SHORTCUT.to_string(),
            DEFAULT_OCR_SHORTCUT.to_string(),
            true,
            fallback_app_settings(),
        ),
    };

    let shutdown_for_hook = Arc::clone(&app_ctx);
    let before_install_hook: BeforeInstallHook = Arc::new(move || {
        shutdown_for_hook.shutdown();
    });

    application.run(move |cx: &mut App| {
        bind_keys(cx);
        // 必须先于任何可见窗口建立：Windows 下关闭最后一个窗口会结束 gpui 消息循环
        let keep_alive_ready = ensure_tray_keep_alive_window(cx);

        let on_quit_ctx = Arc::clone(&app_ctx);
        cx.on_app_quit(move |_cx| {
            let ctx = Arc::clone(&on_quit_ctx);
            async move {
                ctx.shutdown();
            }
        })
        .detach();

        let wakeup = events.wakeup();
        let registration_wake = wakeup.clone();
        hotkey_queue.on_pending(move || registration_wake.notify_one());
        let (send_tray, mut tray_actions) = tray_channel(wakeup.clone());
        let tray_host = NativeTrayHost::new(zh, send_tray)
            .map_err(|err| {
                eprintln!("系统托盘不可用：{err}");
            })
            .ok();
        #[cfg(windows)]
        if tray_host.is_some() && keep_alive_ready {
            ipaste_gpui::windows::main_panel::enable_tray_panel_reuse(cx);
        }
        let (press_tx, mut presses) = unbounded_channel();
        NativeHotkeyHost::on_press(move |id| {
            let _ = press_tx.send(id);
        });
        let hotkey_host = NativeHotkeyHost::new(&main_shortcut, &ocr_shortcut).ok();
        let main_handle: Rc<RefCell<Option<WindowHandle<MainPanelWindow>>>> =
            Rc::new(RefCell::new(None));

        let toggle_panel = {
            let main_handle = Rc::clone(&main_handle);
            let commands = commands.clone();
            let hook = Arc::clone(&before_install_hook);
            let options = opts.clone();
            Rc::new(move |cx: &mut App| {
                let existing = *main_handle.borrow();
                let opened =
                    toggle_main_panel(cx, existing, &commands, Some(Arc::clone(&hook)), &options);
                *main_handle.borrow_mut() = opened;
            })
        };

        // 截图 OCR 流程实体：整个热键泵共享同一个实例，只在启动时构造一次
        let flow = {
            let commands = commands.clone();
            let settings = initial_settings.clone();
            let hook = Arc::clone(&before_install_hook);
            let hide_handle = Rc::clone(&main_handle);
            let hide_main_panel = Rc::new(move |app: &mut App| -> bool {
                let existing = hide_handle.borrow().as_ref().copied();
                let Some(handle) = existing else {
                    return false;
                };
                let closed = handle
                    .update(app, |_view, window, _cx| {
                        window.remove_window();
                    })
                    .is_ok();
                *hide_handle.borrow_mut() = None;
                closed
            });
            let restore_toggle = Rc::clone(&toggle_panel);
            let restore_handle = Rc::clone(&main_handle);
            let restore_main_panel = Rc::new(move |app: &mut App| {
                // A hotkey may already have reopened the panel while the overlay was active.
                let current = *restore_handle.borrow();
                if current.is_none_or(|h| h.update(app, |_, _, _| ()).is_err()) {
                    restore_toggle(app);
                }
            });
            let open_commands = commands.clone();
            let open_hook = Arc::clone(&hook);
            let open_result: ipaste_gpui::screenshot_ocr::OcrResultOpener =
                Rc::new(move |app: &mut App, settings, language, clip, png| {
                    if let Some(handle) = open_ocr_result_window(
                        app,
                        open_commands.clone(),
                        settings.clone(),
                        Some(Arc::clone(&open_hook)),
                    ) {
                        let item_id = clip.id.clone();
                        let _ = handle.update(app, |view, _window, cx| {
                            view.state.selected_language = language;
                            view.start_for_screenshot_with_id(png, item_id, cx);
                        });
                    }
                });
            let flow = cx.new(|_cx| {
                ipaste_gpui::screenshot_ocr::ScreenshotFlowView::new(
                    commands,
                    settings,
                    Some(hook),
                    hide_main_panel,
                    restore_main_panel,
                    open_result,
                )
            });
            // 抓屏/裁剪失败的错误通过结果窗展示（缺模型走设置窗，不经这里）
            let err_commands = app_ctx.commands();
            let err_settings = initial_settings.clone();
            let err_hook = Arc::clone(&before_install_hook);
            let error_opener: ipaste_gpui::screenshot_ocr::OcrErrorOpener =
                Rc::new(move |app: &mut App, message: String| {
                    if let Some(handle) = open_ocr_result_window(
                        app,
                        err_commands.clone(),
                        err_settings.clone(),
                        Some(Arc::clone(&err_hook)),
                    ) {
                        let _ =
                            handle.update(app, |view, _window, cx| view.show_error(message, cx));
                    }
                });
            flow.update(cx, |view, _cx| view.set_error_opener(error_opener));
            flow
        };

        // 首次启动按目标窗口打开（默认展示主面板，便于安装/升级后立即可见）
        match opts.initial_window {
            InitialWindow::Main if opts.background && tray_host.is_some() && keep_alive_ready => {}
            InitialWindow::Main => toggle_panel(cx),
            InitialWindow::Settings => open_settings_window_with_runtime(
                cx,
                Some(commands.clone()),
                Some(Arc::clone(&before_install_hook)),
            ),
            InitialWindow::Viewer => {
                open_clip_viewer_window_for_item(cx, Some(commands.clone()), None);
            }
            InitialWindow::LanSync => open_lan_sync_window(cx, Some(commands.clone())),
            InitialWindow::Update => {
                open_update_dialog_window_with_hook(cx, Some(Arc::clone(&before_install_hook)));
            }
        }

        // Keep the signal independent of window lifetimes, including tray-only startup.
        let pump_commands = commands.clone();
        let pump_hook = Arc::clone(&before_install_hook);
        let pump_ctx = Arc::clone(&app_ctx);
        let pump_events = events;
        let pump_sync = pump_ctx.sync();
        let interval = pump_interval(tray_host.is_some());
        let mut zh = zh;
        let mut pending_notice = if tray_host.is_none() {
            Some(Notice::NoTray)
        } else if !hotkey_host
            .as_ref()
            .is_some_and(NativeHotkeyHost::bindings_ready)
        {
            Some(Notice::Hotkey)
        } else {
            None
        };
        let mut displayed_notice = None;
        wakeup.notify_one();
        let mut append_enabled = false;
        let mut capture_paused = false;
        let refresh_generation = AtomicU64::new(1);
        cx.spawn(async move |cx| loop {
            let mut pressed = wait_for_work(
                &mut presses,
                &wakeup,
                cx.background_executor().timer(interval),
            )
            .await;

            if tray_host.is_none() {
                let exit = cx
                    .update(|app| {
                        let capturing = !matches!(
                            flow.read(app).state,
                            ipaste_gpui::screenshot_ocr::ScreenshotFlow::Idle
                        );
                        should_exit_without_tray(app, capturing)
                    })
                    .unwrap_or(true);
                if exit {
                    if let Some(hk) = &hotkey_host {
                        hk.unregister_all();
                    }
                    pump_ctx.shutdown();
                    let _ = cx.update(|app| app.quit());
                    return;
                }
            }
            for cmd in hotkey_queue.drain_commands() {
                match cmd {
                    HotkeyCommand::Register(req) => req.execute(hotkey_host.as_ref()),
                    HotkeyCommand::SetEnabled(enabled) => {
                        if let Some(hk) = &hotkey_host {
                            if enabled {
                                discard_recording_presses(&mut pressed, &mut presses);
                            }
                            hk.set_enabled(enabled);
                            if enabled && !hk.bindings_ready() {
                                pending_notice = Some(Notice::Hotkey);
                            }
                        }
                    }
                    HotkeyCommand::UnregisterAll => {
                        if let Some(hk) = &hotkey_host {
                            hk.unregister_all();
                        }
                    }
                }
            }
            if let Some(ref hk) = hotkey_host {
                if pending_notice == Some(Notice::Hotkey) && hk.bindings_ready() {
                    pending_notice = None;
                }
                let batch = pressed
                    .into_iter()
                    .chain(std::iter::from_fn(|| presses.try_recv().ok()));
                for action in hk.actions_for(batch) {
                    match action {
                        HotkeyAction::ToggleMainPanel => {
                            let _ = cx.update(|app| toggle_panel(app));
                        }
                        HotkeyAction::TriggerOcr => {
                            let _ = cx.update(|app| {
                                trigger_screenshot_ocr(
                                    app,
                                    &flow,
                                    &pump_commands,
                                    &initial_settings,
                                    Some(Arc::clone(&pump_hook)),
                                )
                            });
                        }
                    }
                }
            }

            while let Ok(action) = tray_actions.try_recv() {
                match action {
                    TrayAction::ToggleMainPanel => {
                        let _ = cx.update(|app| toggle_panel(app));
                    }
                    TrayAction::ToggleCapture => {
                        pump_sync.set_capture_paused(!pump_sync.capture_paused());
                    }
                    TrayAction::OpenSettings => {
                        let cmds = pump_commands.clone();
                        let hook = Arc::clone(&pump_hook);
                        let _ = cx.update(|app| {
                            open_settings_window_with_runtime(app, Some(cmds), Some(hook));
                            app.activate(true);
                        });
                    }
                    TrayAction::OpenLanSync => {
                        let _ = cx.update(|app| {
                            open_lan_sync_window(app, Some(pump_commands.clone()));
                            app.activate(true);
                        });
                    }
                    TrayAction::CheckUpdates => {
                        let hook = Arc::clone(&pump_hook);
                        let _ = cx.update(|app| {
                            open_update_dialog_window_with_hook(app, Some(hook));
                            app.activate(true);
                        });
                    }
                    TrayAction::Quit => {
                        if let Some(hk) = &hotkey_host {
                            hk.unregister_all();
                        }
                        pump_ctx.shutdown();
                        let _ = cx.update(|app| app.quit());
                        return;
                    }
                }
            }

            // 同步事件：配对请求必须让用户看到；收到远端内容时刷新主面板列表。
            {
                // 预览模式下这是未启动的空壳，drain 直接返回空结果。
                let notices = pump_sync.drain();
                if notices.pair_requested {
                    let _ = cx.update(|app| {
                        open_lan_sync_window(app, Some(pump_commands.clone()));
                        app.activate(true);
                    });
                }
                if notices.content_received {
                    pump_events.publish(AppEvent::ListRefreshRequested {
                        generation: refresh_generation.fetch_add(1, Ordering::SeqCst),
                    });
                }
            }

            // Only the application consumes this queue. Closed panels cannot steal
            // events and clipboard payloads cannot accumulate while the tray is idle.
            let batch = pump_events.drain();
            let next_append = pump_sync.append_enabled();
            let paused = pump_sync.capture_paused();
            let previous_zh = zh;
            for event in &batch {
                if let AppEvent::SettingsUpdated { settings } = event {
                    zh = matches!(settings.language, Language::System | Language::ZhCn);
                }
                Notice::observe(&mut pending_notice, event);
            }
            if let Some(tray) = &tray_host {
                if paused != capture_paused || previous_zh != zh {
                    tray.set_labels(zh, paused);
                }
                if displayed_notice != pending_notice || previous_zh != zh {
                    tray.set_status(pending_notice.map_or("iPaste", |n| n.message(zh)));
                    displayed_notice = pending_notice;
                }
            }
            if !batch.is_empty()
                || next_append != append_enabled
                || paused != capture_paused
                || pending_notice.is_some()
            {
                capture_paused = paused;
                append_enabled = next_append;
                let active = *main_handle.borrow();
                if let Some(handle) = active {
                    let had_notice = pending_notice.is_some();
                    if handle
                        .update(cx, |panel, window, cx| {
                            panel.process_events(
                                batch,
                                next_append,
                                pending_notice.take().map(|n| n.message(zh)),
                                window,
                                cx,
                            );
                        })
                        .is_err()
                    {
                        *main_handle.borrow_mut() = None;
                    } else if had_notice {
                        displayed_notice = None;
                        if let Some(tray) = &tray_host {
                            tray.set_status("iPaste");
                        }
                    }
                }
            }
        })
        .detach();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::{pending, ready};
    use std::task::{Context, Wake, Waker};

    #[cfg(windows)]
    #[test]
    fn services_overlap_ui_initialization_but_ui_stays_on_the_calling_thread() {
        let main = std::thread::current().id();
        let (send, wait) = std::sync::mpsc::channel();
        let (id, _, ui) = initialize(
            move || {
                let id = std::thread::current().id();
                send.send(id).unwrap();
                Ok::<_, ()>(id)
            },
            || {
                assert_eq!(std::thread::current().id(), main);
                Rc::new(wait.recv_timeout(Duration::from_secs(3)).unwrap())
            },
        )
        .unwrap();
        assert_ne!(main, id);
        assert_eq!(id, *ui);
    }

    #[test]
    fn failed_startup_never_runs_the_ui() {
        let ran = Cell::new(false);
        let outcome = initialize(|| Err::<(), _>("locked"), || || ran.set(true));
        if let Ok((_, _, run)) = outcome {
            run();
        }
        assert!(matches!(outcome, Err("locked")));
        assert!(!ran.get());
    }

    #[derive(Default)]
    struct WakeCount(AtomicU64);

    impl Wake for WakeCount {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn hotkey_arrival_wakes_idle_pump_without_a_tick_and_keeps_next_press() {
        let (tx, mut rx) = unbounded_channel();
        let signal = tokio::sync::Notify::new();
        let count = Arc::new(WakeCount::default());
        let waker = Waker::from(count.clone());
        let mut cx = Context::from_waker(&waker);
        {
            let mut waiting = pin!(wait_for_work(&mut rx, &signal, pending()));
            assert_eq!(waiting.as_mut().poll(&mut cx), Poll::Pending);
            tx.send(3).unwrap();
            tx.send(5).unwrap();
            assert!(count.0.load(Ordering::SeqCst) > 0);
            assert_eq!(waiting.as_mut().poll(&mut cx), Poll::Ready(Some(3)));
        }
        assert_eq!(rx.try_recv().unwrap(), 5);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn resuming_registered_shortcuts_drops_only_presses_from_before_resume() {
        let (tx, mut rx) = unbounded_channel();
        let mut first = Some(7);
        tx.send(11).unwrap();
        tx.send(7).unwrap();
        discard_recording_presses(&mut first, &mut rx);
        tx.send(7).unwrap();
        tx.send(11).unwrap();
        assert_eq!(first, None);
        assert_eq!(rx.try_recv().unwrap(), 7);
        assert_eq!(rx.try_recv().unwrap(), 11);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn closed_or_idle_hotkey_channel_still_waits_for_tray_ticks() {
        let mut cx = Context::from_waker(Waker::noop());
        let (tx, mut rx) = unbounded_channel();
        let signal = tokio::sync::Notify::new();
        assert_eq!(
            pin!(wait_for_work(&mut rx, &signal, ready(()))).poll(&mut cx),
            Poll::Ready(None)
        );
        drop(tx);
        assert_eq!(
            pin!(wait_for_work(&mut rx, &signal, pending())).poll(&mut cx),
            Poll::Pending
        );
        assert_eq!(
            pin!(wait_for_work(&mut rx, &signal, ready(()))).poll(&mut cx),
            Poll::Ready(None)
        );
    }

    #[test]
    fn background_signals_wake_without_a_timer_and_bursts_leave_no_backlog() {
        let bus = ipaste_gpui::EventBus::new(8);
        let signal = bus.wakeup();
        let (send_tray, mut actions) = tray_channel(signal.clone());
        let (tx, mut rx) = unbounded_channel();
        drop(tx);
        let count = Arc::new(WakeCount::default());
        let waker = Waker::from(count.clone());
        let mut cx = Context::from_waker(&waker);
        {
            let mut waiting = pin!(wait_for_work(&mut rx, &signal, pending()));
            assert_eq!(waiting.as_mut().poll(&mut cx), Poll::Pending);
            send_tray(TrayAction::ToggleMainPanel);
            send_tray(TrayAction::ToggleCapture);
            assert!(count.0.load(Ordering::SeqCst) > 0);
            assert_eq!(waiting.as_mut().poll(&mut cx), Poll::Ready(None));
        }
        assert_eq!(actions.try_recv().unwrap(), TrayAction::ToggleMainPanel);
        assert_eq!(actions.try_recv().unwrap(), TrayAction::ToggleCapture);
        for generation in 1..=1000 {
            bus.publish(AppEvent::ListRefreshRequested { generation });
        }
        assert_eq!(
            pin!(wait_for_work(&mut rx, &signal, pending())).poll(&mut cx),
            Poll::Ready(None)
        );
        assert!(matches!(
            bus.drain().as_slice(),
            [AppEvent::ListRefreshRequested { generation: 1000 }]
        ));
        assert_eq!(
            pin!(wait_for_work(&mut rx, &signal, pending())).poll(&mut cx),
            Poll::Pending
        );
        assert_eq!(pump_interval(true), Duration::from_secs(1));
        assert_eq!(pump_interval(false), Duration::from_millis(50));
    }

    #[test]
    fn successful_paste_clears_old_paste_warning_but_preserves_capture_errors() {
        let result = |copied, pasted| AppEvent::PasteCompleted {
            request_id: 1,
            result: ipaste_core::model::PasteResult {
                copied_to_clipboard: copied,
                pasted_to_target: pasted,
                fallback_reason: None,
            },
        };
        let mut pending = None;
        Notice::observe(&mut pending, &result(false, false));
        assert_eq!(pending, Some(Notice::PasteCancelled));
        Notice::observe(&mut pending, &result(true, false));
        assert_eq!(pending, Some(Notice::PasteFallback));
        Notice::observe(&mut pending, &result(true, true));
        assert_eq!(pending, None);
        pending = Some(Notice::CaptureFailed);
        Notice::observe(&mut pending, &result(true, true));
        assert_eq!(pending, Some(Notice::CaptureFailed));
    }
}
