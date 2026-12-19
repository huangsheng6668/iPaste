//! OCR 识别结果面板：支持折叠/展开、加载态、错误态与识别文本展示。

use gpui::{div, prelude::*, px, IntoElement};

use crate::ocr_state::OcrUiState;
use crate::theme::{ThemeTokens, CARD_RADIUS};

pub fn render_result_panel(state: &OcrUiState, theme: ThemeTokens) -> impl IntoElement {
    if state.collapsed {
        return div()
            .w_full()
            .px(px(10.))
            .py(px(6.))
            .bg(theme.surface)
            .border_t_1()
            .border_color(theme.border_hairline)
            .text_size(px(12.))
            .text_color(theme.text_2)
            .child("OCR Panel (Collapsed)");
    }

    let body_text = if state.recognizing {
        "Recognizing...".to_string()
    } else if let Some(ref err) = state.error {
        format!("Error: {err}")
    } else if state.text.is_empty() {
        "No text recognized yet.".to_string()
    } else {
        state.text.clone()
    };

    div()
        .w_full()
        .p(px(10.))
        .rounded(px(CARD_RADIUS))
        .bg(theme.surface)
        .border_1()
        .border_color(theme.border_hairline)
        .text_size(px(13.))
        .text_color(if state.error.is_some() {
            theme.danger
        } else {
            theme.text_1
        })
        .child(body_text)
}
