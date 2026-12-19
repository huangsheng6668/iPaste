//! 双通道错误展示：持久加载错误横幅 + 瞬态操作错误 toast（仅展示结构化错误码/文案，不泄露正文或密钥）。

use gpui::{div, prelude::*, px, IntoElement};

use crate::theme::ThemeTokens;

pub fn render_error_banner(error: Option<&str>, theme: ThemeTokens) -> impl IntoElement {
    div().w_full().when_some(error, |el, msg| {
        el.px(px(12.))
            .py(px(6.))
            .bg(theme.danger_bg)
            .border_b_1()
            .border_color(theme.danger)
            .text_size(px(12.))
            .text_color(theme.danger)
            .child(msg.to_string())
    })
}

pub fn render_toast(toast: Option<&str>, theme: ThemeTokens) -> impl IntoElement {
    div().w_full().when_some(toast, |el, msg| {
        el.px(px(12.))
            .py(px(5.))
            .bg(theme.surface_inset)
            .border_t_1()
            .border_color(theme.border_hairline)
            .text_size(px(11.))
            .text_color(theme.text_1)
            .child(msg.to_string())
    })
}
