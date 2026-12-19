//! 设置：快捷键分组（主面板与截图 OCR 全局快捷键）。

use gpui::{div, prelude::*, px, IntoElement};
use ipaste_core::model::AppSettings;

use crate::i18n::PrimaryUiStrings;
use crate::theme::ThemeTokens;
use crate::views::settings::general::{kv_row, section_title};

pub fn render_shortcuts_section(
    settings: &AppSettings,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(section_title(strings.settings_shortcuts, theme))
        .child(kv_row("Main Panel Shortcut", &settings.shortcut, theme))
        .child(kv_row(
            "Screenshot OCR Shortcut",
            &settings.ocr_shortcut,
            theme,
        ))
}
