//! 设置：数据与保留分组（保留天数、追加复制超时）。

use gpui::{div, prelude::*, px, IntoElement};
use ipaste_core::model::AppSettings;

use crate::i18n::PrimaryUiStrings;
use crate::theme::ThemeTokens;
use crate::views::settings::general::{kv_row, section_title};

pub fn render_data_section(
    settings: &AppSettings,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(section_title(strings.settings_data, theme))
        .child(kv_row(
            "Retention Days",
            &format!("{} d", settings.retention_days),
            theme,
        ))
        .child(kv_row(
            "Append Copy Timeout",
            &format!("{} min", settings.append_copy_timeout_minutes),
            theme,
        ))
}
