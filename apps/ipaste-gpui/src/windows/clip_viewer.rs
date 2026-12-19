//! GPUI 内容查看器窗口壳（840×620，按 ID 加载正文/图片，不通过 URL/存储传全文）。

use gpui::{div, prelude::*, px, Context, IntoElement, Render, Window};
use ipaste_core::model::Language;

use crate::i18n::strings_for;
use crate::ocr_state::{reduce_ocr_ui, OcrUiEffect, OcrUiEvent, OcrUiState};
use crate::theme::ThemeMode;
use crate::viewer_state::{reduce_viewer, ViewerEffect, ViewerEvent, ViewerState};
use crate::views::main_panel::toast::render_error_banner;
use crate::views::viewer::image_stage::render_image_stage;
use crate::views::viewer::ocr_slot::render_ocr_slot;
use crate::views::viewer::text_editor::render_text_editor;
use crate::views::viewer::toolbar::render_viewer_toolbar;

pub struct ClipViewerWindow {
    pub state: ViewerState,
    pub ocr_state: OcrUiState,
    pub language: Language,
    pub theme_mode: ThemeMode,
}

impl ClipViewerWindow {
    pub fn new(_window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self {
            state: ViewerState::default(),
            ocr_state: OcrUiState::default(),
            language: Language::ZhCn,
            theme_mode: ThemeMode::System,
        }
    }

    pub fn dispatch(&mut self, event: ViewerEvent, cx: &mut Context<Self>) -> Vec<ViewerEffect> {
        let effects = reduce_viewer(&mut self.state, event);
        cx.notify();
        effects
    }

    pub fn dispatch_ocr(&mut self, event: OcrUiEvent, cx: &mut Context<Self>) -> Vec<OcrUiEffect> {
        let effects = reduce_ocr_ui(&mut self.ocr_state, event);
        cx.notify();
        effects
    }
}

impl Render for ClipViewerWindow {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let system_dark = matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        let theme = self.theme_mode.resolve(system_dark);
        let strings = strings_for(self.language);

        let is_image = self
            .state
            .loaded_item
            .as_ref()
            .is_some_and(|i| i.clip_type == "image");

        div()
            .size_full()
            .bg(theme.bg_app)
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(render_viewer_toolbar(&self.state, strings, theme))
            .child(render_error_banner(self.state.error.as_deref(), theme))
            .when(self.state.close_confirm_open, |el| {
                el.child(
                    div()
                        .w_full()
                        .px(px(12.))
                        .py(px(8.))
                        .bg(theme.danger_bg)
                        .border_b_1()
                        .border_color(theme.danger)
                        .text_size(px(12.))
                        .text_color(theme.danger)
                        .child(strings.viewer_unsaved_prompt),
                )
            })
            .child(if is_image {
                let path = self
                    .state
                    .loaded_item
                    .as_ref()
                    .map(|i| i.text.as_str())
                    .unwrap_or("");
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(render_image_stage(
                        path,
                        self.state.zoom_percent,
                        self.state.rotation_degrees,
                        theme,
                    ))
                    .child(render_ocr_slot(&self.ocr_state, theme))
                    .into_any_element()
            } else {
                render_text_editor(&self.state.draft_text, theme).into_any_element()
            })
    }
}
