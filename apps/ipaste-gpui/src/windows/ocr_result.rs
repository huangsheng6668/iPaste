//! 独立截图 OCR 结果窗口壳（支持引擎/语言实时切换重跑、折叠与词级覆盖层）。

use gpui::{div, prelude::*, px, Context, IntoElement, Render, Window};

use crate::ocr_state::{reduce_ocr_ui, OcrUiEffect, OcrUiEvent, OcrUiState};
use crate::theme::ThemeMode;
use crate::views::ocr::engine_select::render_engine_select;
use crate::views::ocr::language_select::render_language_select;
use crate::views::ocr::result_panel::render_result_panel;
use crate::views::ocr::token_layer::render_token_layer;

pub struct OcrResultWindow {
    pub state: OcrUiState,
    pub theme_mode: ThemeMode,
}

impl OcrResultWindow {
    pub fn new(_window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self {
            state: OcrUiState::default(),
            theme_mode: ThemeMode::System,
        }
    }

    pub fn dispatch(&mut self, event: OcrUiEvent, cx: &mut Context<Self>) -> Vec<OcrUiEffect> {
        let effects = reduce_ocr_ui(&mut self.state, event);
        cx.notify();
        effects
    }
}

impl Render for OcrResultWindow {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let system_dark = matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        let theme = self.theme_mode.resolve(system_dark);

        div()
            .size_full()
            .bg(theme.bg_app)
            .p(px(12.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(render_engine_select(
                        self.state.selected_engine,
                        self.state.cloud_configured,
                        theme,
                    ))
                    .child(render_language_select(self.state.selected_language, theme)),
            )
            .child(render_token_layer(
                &self.state.words,
                self.state.token_geometry_valid,
                theme,
            ))
            .child(render_result_panel(&self.state, theme))
    }
}
