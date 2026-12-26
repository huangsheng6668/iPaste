//! iPaste 原生 GPUI 桌面入口：
//! - 正常安装启动默认进入生产模式（继承 `com.ipaste.desktop` 数据目录与 `iPaste` 系统凭据、
//!   后台剪贴板轮询、系统托盘常驻、全局热键唤起与应用内签名更新）；
//! - 传入 `--data-dir` / `--seed-demo` / `--preview` / `--bench-ready-exit` 时自动进入隔离安全 Preview 模式，
//!   绝不触碰生产数据、系统凭据、剪贴板、热键或托盘。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{App, AppContext, Application, WindowHandle};
use ipaste_core::events::AppEvent;
use ipaste_core::model::{AppSettings, Language};
use ipaste_core::util::{DEFAULT_OCR_SHORTCUT, DEFAULT_SHORTCUT};
use ipaste_gpui::app::{
    assert_safe_isolated_data_dir, open_clip_viewer_window_for_item, open_lan_sync_window,
    open_main_panel_window_with_options, open_main_panel_window_with_runtime,
    open_ocr_result_window, open_settings_window_with_commands, open_settings_window_with_runtime,
    open_update_dialog_window, open_update_dialog_window_with_hook, start_preview_context,
    start_production_context, InitialWindow, LaunchOptions,
};
use ipaste_gpui::assets::IpasteAssets;
use ipaste_gpui::bind_keys;
use ipaste_gpui::screenshot_ocr::trigger_screenshot_ocr;
use ipaste_gpui::windows::keep_alive::ensure_tray_keep_alive_window;
use ipaste_gpui::windows::main_panel::MainPanelWindow;
use ipaste_gpui::windows::update_dialog::BeforeInstallHook;
use ipaste_platform::native_hotkey::{HotkeyAction, HotkeyCommand, NativeHotkeyHost};
use ipaste_platform::native_tray::{NativeTrayHost, TrayAction};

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
    let app_ctx = start_preview_context(data_dir).expect("启动隔离 Preview 上下文失败");
    let commands = app_ctx.commands();
    if opts.seed_demo {
        if let Err(err) = commands.seed_demo_if_empty().recv() {
            eprintln!("写入演示数据失败：{err}");
        }
    }

    Application::new()
        .with_assets(IpasteAssets)
        .run(move |cx: &mut App| {
            bind_keys(cx);
            let shutdown_ctx = Rc::new(app_ctx);
            let on_close_ctx = Rc::clone(&shutdown_ctx);
            let on_quit_ctx = Rc::clone(&shutdown_ctx);
            cx.on_window_closed(move |cx| {
                if cx.windows().is_empty() {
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

            let bench_start = opts.bench_ready_exit.then_some(start_instant);
            match opts.initial_window {
                InitialWindow::Main => open_main_panel_window_with_options(
                    cx,
                    Some(commands),
                    opts.popup,
                    opts.frameless,
                    opts.layout_override,
                    bench_start,
                ),
                InitialWindow::Settings => open_settings_window_with_commands(cx, Some(commands)),
                InitialWindow::Viewer => open_clip_viewer_window_for_item(cx, Some(commands), None),
                InitialWindow::LanSync => open_lan_sync_window(cx, None),
                InitialWindow::Update => open_update_dialog_window(cx),
            }
            cx.activate(true);
        });
}

/// 快照读取失败时的兜底设置（与设置窗默认脱敏设置一致，仅用于让 UI 仍能启动）。
fn fallback_app_settings() -> AppSettings {
    ipaste_gpui::windows::settings::default_masked_settings()
}

fn run_production(opts: LaunchOptions) {
    let (app_ctx, hotkey_queue) = match start_production_context() {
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
    let (main_shortcut, ocr_shortcut, zh, initial_settings) = match commands.snapshot().recv() {
        Ok(snap) => (
            snap.settings.shortcut.clone(),
            snap.settings.ocr_shortcut.clone(),
            matches!(snap.settings.language, Language::System | Language::ZhCn),
            snap.settings,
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

    Application::new()
        .with_assets(IpasteAssets)
        .run(move |cx: &mut App| {
            bind_keys(cx);
            // 必须先于任何可见窗口建立：Windows 下关闭最后一个窗口会结束 gpui 消息循环
            ensure_tray_keep_alive_window(cx);

            let on_quit_ctx = Arc::clone(&app_ctx);
            cx.on_app_quit(move |_cx| {
                let ctx = Arc::clone(&on_quit_ctx);
                async move {
                    ctx.shutdown();
                }
            })
            .detach();

            let tray_host = NativeTrayHost::new(zh).ok();
            let hotkey_host = NativeHotkeyHost::new(&main_shortcut, &ocr_shortcut).ok();
            let main_handle: Rc<RefCell<Option<WindowHandle<MainPanelWindow>>>> =
                Rc::new(RefCell::new(None));

            let toggle_panel = {
                let main_handle = Rc::clone(&main_handle);
                let commands = commands.clone();
                let events = events.clone();
                let hook = Arc::clone(&before_install_hook);
                let popup = opts.popup;
                let frameless = opts.frameless;
                let layout_override = opts.layout_override;
                Rc::new(move |cx: &mut App| {
                    let existing = main_handle.borrow().as_ref().copied();
                    if let Some(handle) = existing {
                        let closed = handle
                            .update(cx, |_view, window, _cx| {
                                window.remove_window();
                            })
                            .is_ok();
                        *main_handle.borrow_mut() = None;
                        if closed {
                            return;
                        }
                    }
                    commands.capture_frontmost_target();
                    let opened = open_main_panel_window_with_runtime(
                        cx,
                        Some(commands.clone()),
                        Some(events.clone()),
                        true,
                        Some(Arc::clone(&hook)),
                        popup,
                        frameless,
                        layout_override,
                        None,
                    );
                    *main_handle.borrow_mut() = opened;
                    cx.activate(true);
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
                let restore_main_panel = Rc::new(move |app: &mut App| {
                    restore_toggle(app);
                });
                let open_commands = commands.clone();
                let open_settings = settings.clone();
                let open_hook = Arc::clone(&hook);
                let open_result: ipaste_gpui::screenshot_ocr::OcrResultOpener =
                    Rc::new(move |app: &mut App, clip, png| {
                        if let Some(handle) = open_ocr_result_window(
                            app,
                            open_commands.clone(),
                            open_settings.clone(),
                            Some(Arc::clone(&open_hook)),
                        ) {
                            let item_id = clip.id.clone();
                            let _ = handle.update(app, |view, _window, cx| {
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
                            let _ = handle
                                .update(app, |view, _window, cx| view.show_error(message, cx));
                        }
                    });
                flow.update(cx, |view, _cx| view.set_error_opener(error_opener));
                flow
            };

            // 首次启动按目标窗口打开（默认展示主面板，便于安装/升级后立即可见）
            match opts.initial_window {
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

            // 主线程 50ms 轻量事件泵：响应托盘点击/菜单、全局热键与热键动态改绑
            let pump_commands = commands.clone();
            let pump_hook = Arc::clone(&before_install_hook);
            let pump_ctx = Arc::clone(&app_ctx);
            let pump_events = events.clone();
            let refresh_generation = AtomicU64::new(1);
            cx.spawn(async move |cx| loop {
                cx.background_executor()
                    .timer(Duration::from_millis(50))
                    .await;

                if let Some(ref hk) = hotkey_host {
                    for cmd in hotkey_queue.drain_commands() {
                        match cmd {
                            HotkeyCommand::UpdateMain(spec) => {
                                let _ = hk.register_main(&spec);
                            }
                            HotkeyCommand::UpdateOcr(spec) => {
                                let _ = hk.register_ocr(&spec);
                            }
                            HotkeyCommand::SetEnabled(enabled) => {
                                hk.set_enabled(enabled);
                            }
                            HotkeyCommand::UnregisterAll => {
                                hk.unregister_all();
                            }
                        }
                    }
                    for action in hk.poll_actions() {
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

                // 同步事件：配对请求必须让用户看到；收到远端内容时刷新主面板列表。
                {
                    // 预览模式下这是未启动的空壳，drain 直接返回空结果。
                    let notices = pump_ctx.sync().drain();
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

                if let Some(ref tray) = tray_host {
                    for action in tray.poll_actions() {
                        match action {
                            TrayAction::ToggleMainPanel => {
                                let _ = cx.update(|app| toggle_panel(app));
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
                                pump_ctx.shutdown();
                                let _ = cx.update(|app| app.quit());
                                return;
                            }
                        }
                    }
                }
            })
            .detach();
        });
}
