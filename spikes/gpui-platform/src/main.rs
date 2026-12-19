//! Task 0.3 / 0.4 独立 GPUI 可行性验证 GUI 入口（仅编译与手动真机验证用）。
//!
//! 本程序完全隔离：不打开数据库、不读取 keyring、不监听剪贴板、
//! 不注册全局热键、不创建托盘图标、不抓取屏幕、不连接任何网络。
//!
//! 支持可选参数：
//! - `--popup`：使用 `WindowKind::PopUp`（Windows: WS_EX_TOOLWINDOW，macOS: NSPanel）
//! - `--frameless`：无系统标题栏（`titlebar: None`）

use gpui::{
    div, prelude::*, px, rgb, size, App, Application, Bounds, Context, Entity, Focusable, Render,
    TitlebarOptions, Window, WindowBounds, WindowKind, WindowOptions,
};
use gpui_platform_spike::{bind_keys, TextInputWindow};

struct SpikeShell {
    input: Entity<TextInputWindow>,
    mode_label: &'static str,
}

impl SpikeShell {
    fn new(input: Entity<TextInputWindow>, mode_label: &'static str) -> Self {
        Self { input, mode_label }
    }
}

impl Render for SpikeShell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.input.read(cx);
        let active = if state.is_window_active() {
            "active"
        } else {
            "inactive"
        };
        let composing = if state.is_composing() {
            "composing"
        } else {
            "idle"
        };
        let utf8_bytes = state.text().len();
        let utf16_units = state.utf16_len();

        div()
            .flex()
            .flex_col()
            .size_full()
            .gap(px(12.))
            .p(px(16.))
            .bg(rgb(0xf8fafc))
            .text_color(rgb(0x0f172a))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("iPaste GPUI Spike (Isolated)"),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(0x475569))
                            .child("Isolated spike — no DB, keyring, clipboard, hotkey, tray, or network"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .text_color(rgb(0x334155))
                    .child(badge(format!("mode: {}", self.mode_label)))
                    .child(badge(format!("window: {active}")))
                    .child(badge(format!("IME: {composing}")))
                    .child(badge(format!("bytes: {utf8_bytes} / utf16: {utf16_units}"))),
            )
            .child(self.input.clone())
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(rgb(0x64748b))
                    .child("Esc clears active IME composition; Esc when idle or closing the window exits cleanly."),
            )
    }
}

fn badge(text: String) -> impl IntoElement {
    div()
        .px(px(8.))
        .py(px(3.))
        .rounded(px(6.))
        .border_1()
        .border_color(rgb(0xcbd5e1))
        .bg(rgb(0xffffff))
        .child(text)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let is_popup = args.iter().any(|a| a == "--popup");
    let is_frameless = args.iter().any(|a| a == "--frameless");

    let kind = if is_popup {
        WindowKind::PopUp
    } else {
        WindowKind::Normal
    };
    let mode_label = match (is_popup, is_frameless) {
        (true, true) => "popup+frameless",
        (true, false) => "popup",
        (false, true) => "normal+frameless",
        (false, false) => "normal",
    };

    Application::new().run(move |cx: &mut App| {
        bind_keys(cx);
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let bounds = Bounds::centered(None, size(px(560.), px(620.)), cx);
        let titlebar = if is_frameless {
            None
        } else {
            Some(TitlebarOptions {
                title: Some("iPaste GPUI Spike (Isolated)".into()),
                ..Default::default()
            })
        };

        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            kind,
            titlebar,
            focus: true,
            show: true,
            is_movable: true,
            is_resizable: true,
            window_min_size: Some(size(px(360.), px(240.))),
            ..Default::default()
        };

        let _ = cx.open_window(options, |window, cx| {
            let input = cx.new(|cx| TextInputWindow::new(window, cx));
            let focus = input.read(cx).focus_handle(cx);
            window.focus(&focus);
            cx.new(|_cx| SpikeShell::new(input, mode_label))
        });
        cx.activate(true);
    });
}
