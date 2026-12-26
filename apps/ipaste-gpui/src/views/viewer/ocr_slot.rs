//! 图片查看器内嵌 OCR 面板槽位：集成引擎选择、语言选择、词级覆盖与结果展示。

use std::rc::Rc;

use gpui::{div, prelude::*, px, IntoElement};

use crate::ocr_state::OcrUiState;
use crate::theme::ThemeTokens;
use crate::views::ocr::engine_select::render_engine_select;
use crate::views::ocr::language_select::render_language_select;
use crate::views::ocr::result_panel::render_result_panel;
use crate::views::ocr::token_layer::render_token_layer;

pub fn render_ocr_slot(state: &OcrUiState, theme: ThemeTokens) -> impl IntoElement {
    div()
        .w_full()
        .flex_shrink_0()
        .px(px(12.))
        .py(px(8.))
        .border_t_1()
        .border_color(theme.border_hairline)
        .bg(theme.surface_inset)
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(render_engine_select(
                    state.selected_engine,
                    state.cloud_configured,
                    theme,
                    &[],
                    Rc::new(|_, _, _| {}),
                ))
                .child(render_language_select(state.selected_language, theme)),
        )
        .child(render_token_layer(
            &state.words,
            state.token_geometry_valid,
            theme,
        ))
        .child(render_result_panel(
            state,
            crate::views::ocr::result_panel::ocr_result_strings(true),
            theme,
            Rc::new(|_, _, _| {}),
        ))
}
