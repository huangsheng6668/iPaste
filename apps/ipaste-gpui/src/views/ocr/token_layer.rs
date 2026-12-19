//! OCR 词级覆盖层：仅在 `token_geometry_valid` 时渲染词级高亮标签。

use gpui::{div, prelude::*, px, IntoElement};
use ipaste_ocr::types::OcrWord;

use crate::theme::{ThemeTokens, CONTROL_RADIUS};

pub fn render_token_layer(
    words: &[OcrWord],
    geometry_valid: bool,
    theme: ThemeTokens,
) -> impl IntoElement {
    if !geometry_valid || words.is_empty() {
        return div();
    }
    div()
        .flex()
        .flex_row()
        .flex_wrap()
        .gap(px(4.))
        .children(words.iter().take(64).map(|w| {
            div()
                .px(px(4.))
                .py(px(2.))
                .rounded(px(CONTROL_RADIUS))
                .border_1()
                .border_color(theme.accent)
                .bg(theme.row_selected)
                .text_size(px(11.))
                .text_color(theme.text_1)
                .child(w.text.clone())
        }))
}
