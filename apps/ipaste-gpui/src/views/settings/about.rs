//! 设置：关于分组（版本、构建目标与隔离渠道说明）。

use gpui::{div, prelude::*, px, IntoElement};

use crate::i18n::PrimaryUiStrings;
use crate::theme::ThemeTokens;
use crate::views::settings::general::{kv_row, section_title};

pub fn render_about_section(
    version: &str,
    channel: &str,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(section_title(strings.settings_about, theme))
        .child(kv_row("Product", strings.app_title, theme))
        .child(kv_row("Version", version, theme))
        .child(kv_row("Channel", channel, theme))
}
