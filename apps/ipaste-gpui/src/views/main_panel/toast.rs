//! 双通道状态反馈条：持久加载错误横幅 + 瞬态操作提示 toast（仅展示结构化脱敏文案）。

use gpui::{div, prelude::*, px, FontWeight, IntoElement};

use crate::assets::icon;
use crate::theme::ThemeTokens;

pub fn render_error_banner(error: Option<&str>, theme: ThemeTokens) -> impl IntoElement {
    div().w_full().when_some(error, |el, msg| {
        el.px(px(12.))
            .py(px(7.))
            .bg(theme.danger_bg)
            .border_b_1()
            .border_color(theme.danger_border)
            .flex()
            .items_center()
            .gap(px(7.))
            .child(icon("alert-circle", 13.5, theme.danger))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.danger)
                    .child(msg.to_string()),
            )
    })
}

pub fn render_toast(toast: Option<&str>, theme: ThemeTokens) -> impl IntoElement {
    div().w_full().when_some(toast, |el, msg| {
        el.px(px(12.))
            .py(px(6.))
            .bg(theme.accent_soft)
            .border_t_1()
            .border_color(theme.border_accent)
            .flex()
            .items_center()
            .gap(px(6.))
            .child(icon("check", 12.5, theme.accent_strong))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.accent_strong)
                    .child(msg.to_string()),
            )
    })
}
