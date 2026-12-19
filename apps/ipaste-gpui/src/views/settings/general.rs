//! 设置：通用分组（语言、主题、主面板布局与默认打开行为）。

use gpui::{div, prelude::*, px, IntoElement};
use ipaste_core::model::AppSettings;

use crate::i18n::PrimaryUiStrings;
use crate::theme::{ThemeMode, ThemeTokens};

pub fn render_general_section(
    settings: &AppSettings,
    theme_mode: ThemeMode,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(section_title(strings.settings_general, theme))
        .child(kv_row("Language", settings.language.as_db_str(), theme))
        .child(kv_row(
            "Theme",
            match theme_mode {
                ThemeMode::System => "system",
                ThemeMode::Light => "light",
                ThemeMode::Dark => "dark",
            },
            theme,
        ))
        .child(kv_row(
            "Panel Layout",
            settings.panel_layout.as_db_str(),
            theme,
        ))
        .child(kv_row(
            "Open Behavior",
            settings.panel_open_behavior.as_db_str(),
            theme,
        ))
}

pub(super) fn section_title(title: &'static str, theme: ThemeTokens) -> impl IntoElement {
    div()
        .pb(px(6.))
        .border_b_1()
        .border_color(theme.border_hairline)
        .text_size(px(14.))
        .text_color(theme.text_1)
        .child(title)
}

pub(super) fn kv_row(label: &str, value: &str, theme: ThemeTokens) -> impl IntoElement {
    div()
        .w_full()
        .py(px(6.))
        .border_b_1()
        .border_color(theme.border_hairline)
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .text_size(px(12.))
                .text_color(theme.text_2)
                .child(label.to_string()),
        )
        .child(
            div()
                .text_size(px(12.))
                .text_color(theme.text_1)
                .child(value.to_string()),
        )
}
