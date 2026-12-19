//! OCR 语言选择器：保留五种识别语言选项（auto / zh-Hans / zh-Hant / en / ja）。

use gpui::{div, prelude::*, px, IntoElement};
use ipaste_ocr::types::OcrLanguage;

use crate::theme::{ThemeTokens, CONTROL_RADIUS};

pub fn render_language_select(selected: OcrLanguage, theme: ThemeTokens) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(4.))
        .children(OcrLanguage::ALL.into_iter().map(|lang| {
            let active = lang == selected;
            div()
                .px(px(7.))
                .py(px(3.))
                .rounded(px(CONTROL_RADIUS))
                .border_1()
                .border_color(if active {
                    theme.accent
                } else {
                    theme.border_hairline
                })
                .bg(if active {
                    theme.row_selected
                } else {
                    theme.surface
                })
                .text_size(px(11.))
                .text_color(if active {
                    theme.accent_strong
                } else {
                    theme.text_2
                })
                .child(lang.as_code())
        }))
}
