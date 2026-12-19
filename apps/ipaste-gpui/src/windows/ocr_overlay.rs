//! 截图全屏选区遮罩窗口壳（单显示器冻结帧渲染，Esc 立即取消并清空选区）。

use gpui::{div, prelude::*, Context, IntoElement, Render, Window};
use ipaste_platform::capture::PhysicalRect;

use crate::theme::ThemeMode;
use crate::views::ocr::selection_layer::render_selection_layer;

pub struct OcrOverlayWindow {
    pub display_id: String,
    pub selection: Option<PhysicalRect>,
    pub cancelled: bool,
    pub theme_mode: ThemeMode,
}

impl OcrOverlayWindow {
    pub fn new(display_id: String, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self {
            display_id,
            selection: None,
            cancelled: false,
            theme_mode: ThemeMode::System,
        }
    }

    pub fn update_selection(&mut self, rect: Option<PhysicalRect>, cx: &mut Context<Self>) {
        self.selection = rect;
        cx.notify();
    }

    pub fn cancel(&mut self, cx: &mut Context<Self>) {
        self.selection = None;
        self.cancelled = true;
        cx.notify();
    }
}

impl Render for OcrOverlayWindow {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let system_dark = matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        let theme = self.theme_mode.resolve(system_dark);
        div().size_full().child(render_selection_layer(
            &self.display_id,
            self.selection,
            theme,
        ))
    }
}
