//! iPaste 原生 GPUI 预览入口（默认仅在临时隔离目录启动，绝不碰生产数据或系统凭据）。

use std::time::Instant;

use gpui::{App, Application};
use ipaste_gpui::app::{
    assert_safe_isolated_data_dir, open_clip_viewer_window_for_item, open_lan_sync_window,
    open_main_panel_window_with_options, open_settings_window_with_commands,
    open_update_dialog_window, start_preview_context, InitialWindow, LaunchOptions,
};
use ipaste_gpui::assets::IpasteAssets;
use ipaste_gpui::bind_keys;

fn main() {
    let opts = match LaunchOptions::parse(std::env::args().skip(1)) {
        Ok(opts) => opts,
        Err(err) => {
            eprintln!("{err}\n{}", LaunchOptions::usage());
            std::process::exit(2);
        }
    };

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
            let shutdown_ctx = std::rc::Rc::new(app_ctx);
            let on_close_ctx = std::rc::Rc::clone(&shutdown_ctx);
            let on_quit_ctx = std::rc::Rc::clone(&shutdown_ctx);
            cx.on_window_closed(move |cx| {
                if cx.windows().is_empty() {
                    on_close_ctx.shutdown();
                    cx.quit();
                }
            })
            .detach();
            cx.on_app_quit(move |_cx| {
                let ctx = std::rc::Rc::clone(&on_quit_ctx);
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
                InitialWindow::LanSync => open_lan_sync_window(cx),
                InitialWindow::Update => open_update_dialog_window(cx),
            }
            cx.activate(true);
        });
}
