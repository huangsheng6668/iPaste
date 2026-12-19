//! 设置：系统权限分组（辅助功能与屏幕录制权限独立展示，拒绝时仍保持基本剪贴板历史可用）。

use gpui::{div, prelude::*, px, IntoElement};

use crate::i18n::PrimaryUiStrings;
use crate::theme::ThemeTokens;
use crate::views::settings::general::{kv_row, section_title};

pub fn render_permissions_section(
    accessibility_granted: bool,
    screen_recording_granted: bool,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(section_title(strings.settings_permissions, theme))
        .child(kv_row(
            "Accessibility (Direct Paste)",
            if accessibility_granted {
                "Granted"
            } else {
                "Not Granted"
            },
            theme,
        ))
        .child(kv_row(
            "Screen Recording (Screenshot OCR)",
            if screen_recording_granted {
                "Granted"
            } else {
                "Not Granted"
            },
            theme,
        ))
}
