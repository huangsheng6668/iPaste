//! 设置窗口 OCR 识别页签（展示脱敏配置状态，绝不渲染任何明文 API Key）。

use gpui::{div, prelude::*, px, IntoElement};
use ipaste_core::model::{AppSettings, OcrEngine, OcrMode};

use crate::i18n::PrimaryUiStrings;
use crate::theme::{ThemeTokens, CARD_RADIUS};

pub fn render_ocr_section(
    settings: &AppSettings,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
) -> impl IntoElement {
    let engine_label = match settings.ocr_engine {
        OcrEngine::Local => "Local (Vision / PaddleOCR)",
        OcrEngine::Manga => "Manga-OCR (mocr_engine sidecar)",
        OcrEngine::Openai => "OpenAI Compatible",
    };
    let mode_label = match settings.ocr_mode {
        OcrMode::Fast => "Fast",
        OcrMode::Best => "Best",
    };
    let cloud_status = if settings.cloud_ocr.configured {
        format!(
            "Configured ({} profiles, {} prompts)",
            settings.cloud_ocr.openai_profiles.len(),
            settings.cloud_ocr.custom_prompts.len()
        )
    } else {
        "Not configured (local-only until configured)".to_string()
    };

    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .text_size(px(15.))
                .text_color(theme.text_1)
                .child(strings.settings_ocr),
        )
        .child(
            div()
                .p(px(10.))
                .rounded(px(CARD_RADIUS))
                .border_1()
                .border_color(theme.border_hairline)
                .bg(theme.surface_inset)
                .flex()
                .flex_col()
                .gap(px(6.))
                .text_size(px(12.))
                .text_color(theme.text_2)
                .child(format!("Engine: {engine_label}"))
                .child(format!("Local Mode: {mode_label}"))
                .child(format!("Cloud Endpoint: {cloud_status}")),
        )
}
