//! OCR 引擎选择器：展示三类引擎与云端配置状态（用户显式选择前不发起任何云端传输）。

use gpui::{div, prelude::*, px, IntoElement};
use ipaste_ocr::types::OcrEngineId;

use crate::theme::{ThemeTokens, CONTROL_RADIUS};

pub fn render_engine_select(
    selected: OcrEngineId,
    cloud_configured: bool,
    theme: ThemeTokens,
) -> impl IntoElement {
    let engines = [
        (OcrEngineId::Local, "Local"),
        (OcrEngineId::Manga, "Manga-OCR"),
        (
            OcrEngineId::Openai,
            if cloud_configured {
                "OpenAI (Ready)"
            } else {
                "OpenAI (Unconfigured)"
            },
        ),
    ];
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .children(engines.into_iter().map(|(id, label)| {
            let active = id == selected;
            div()
                .px(px(8.))
                .py(px(4.))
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
                .text_size(px(12.))
                .text_color(if active {
                    theme.accent_strong
                } else {
                    theme.text_2
                })
                .child(label)
        }))
}
