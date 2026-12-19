//! iPaste 原生 GPUI 预览入口（默认仅在临时隔离目录启动，绝不碰生产数据或系统凭据）。

use gpui::{App, Application};
use ipaste_gpui::app::{open_main_panel_window, start_preview_context};
use ipaste_gpui::bind_keys;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let is_popup = args.iter().any(|a| a == "--popup");
    let is_frameless = args.iter().any(|a| a == "--frameless");

    let preview_dir = std::env::temp_dir().join("ipaste-gpui-preview-runtime");
    let app_ctx = start_preview_context(preview_dir).expect("启动隔离 Preview 上下文失败");
    let commands = app_ctx.commands();

    Application::new().run(move |cx: &mut App| {
        bind_keys(cx);
        let shutdown_ctx = std::rc::Rc::new(app_ctx);
        let on_close_ctx = std::rc::Rc::clone(&shutdown_ctx);
        cx.on_window_closed(move |cx| {
            if cx.windows().is_empty() {
                on_close_ctx.shutdown();
                cx.quit();
            }
        })
        .detach();

        open_main_panel_window(cx, Some(commands), is_popup, is_frameless);
        cx.activate(true);
    });
}
