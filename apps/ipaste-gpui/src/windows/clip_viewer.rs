//! GPUI 内容查看器窗口壳（840×620，按 ID 加载正文/图片，不通过 URL/存储传全文）。

use gpui::{div, prelude::*, px, Context, FontWeight, IntoElement, MouseButton, Render, Window};
use ipaste_core::model::Language;

use crate::assets::icon;
use crate::i18n::strings_for;
use crate::ocr_state::{reduce_ocr_ui, OcrUiEffect, OcrUiEvent, OcrUiState};
use crate::theme::{ui_font_family, ThemeMode, CONTROL_RADIUS};
use crate::viewer_state::{reduce_viewer, ViewerEffect, ViewerEvent, ViewerState};
use crate::views::main_panel::toast::render_error_banner;
use crate::views::viewer::image_stage::render_image_stage;
use crate::views::viewer::ocr_slot::render_ocr_slot;
use crate::views::viewer::text_editor::render_text_editor;
use crate::views::viewer::toolbar::{render_viewer_toolbar, ViewerToolbarAction};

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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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

        let viewer_entity = cx.entity().downgrade();

        div()
            .size_full()
            .font_family(ui_font_family())
            .bg(theme.bg_app)
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(render_viewer_toolbar(
                &self.state,
                self.language,
                strings,
                theme,
                move |action, window, cx| {
                    let _ = viewer_entity.update(cx, |view, cx| match action {
                        ViewerToolbarAction::Copy => {
                            cx.notify();
                        }
                        ViewerToolbarAction::Save => {
                            view.dispatch(ViewerEvent::SaveRequested, cx);
                        }
                        ViewerToolbarAction::Close => {
                            let effects = view.dispatch(ViewerEvent::RequestClose, cx);
                            if effects.contains(&ViewerEffect::CloseWindow) {
                                window.remove_window();
                            }
                        }
                    });
                },
            ))
            .child(render_error_banner(self.state.error.as_deref(), theme))
            .when(self.state.close_confirm_open, |el| {
                el.child(
                    div()
                        .w_full()
                        .px(px(14.))
                        .py(px(9.))
                        .bg(theme.danger_bg)
                        .border_b_1()
                        .border_color(theme.danger_border)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .child(icon("alert-circle", 14.0, theme.danger))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.danger)
                                        .child(strings.viewer_unsaved_prompt),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .px(px(9.))
                                        .py(px(3.))
                                        .rounded(px(CONTROL_RADIUS))
                                        .cursor_pointer()
                                        .border_1()
                                        .border_color(theme.border_hairline)
                                        .bg(theme.surface)
                                        .text_size(px(11.5))
                                        .text_color(theme.text_1)
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _ev, _window, cx| {
                                                this.dispatch(ViewerEvent::CancelClosePrompt, cx);
                                            }),
                                        )
                                        .child(strings.viewer_cancel),
                                )
                                .child(
                                    div()
                                        .px(px(9.))
                                        .py(px(3.))
                                        .rounded(px(CONTROL_RADIUS))
                                        .cursor_pointer()
                                        .bg(theme.danger)
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.on_danger)
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _ev, window, cx| {
                                                let effects = this.dispatch(
                                                    ViewerEvent::ConfirmDiscardAndClose,
                                                    cx,
                                                );
                                                if effects.contains(&ViewerEffect::CloseWindow) {
                                                    window.remove_window();
                                                }
                                            }),
                                        )
                                        .child(strings.viewer_discard),
                                ),
                        ),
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
