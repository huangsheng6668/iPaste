//! 主面板顶部搜索栏（发丝线内嵌输入框 + 状态徽章）。

use gpui::{div, prelude::*, px, Entity, IntoElement};

use crate::i18n::PrimaryUiStrings;
use crate::text_input::TextInputWindow;
use crate::theme::ThemeTokens;

pub fn render_search_bar(
    input: Entity<TextInputWindow>,
    is_append_copy: bool,
    is_listening: bool,
    loading: bool,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
) -> impl IntoElement {
    div()
        .w_full()
        .px(px(12.))
        .pt(px(10.))
        .pb(px(8.))
        .border_b_1()
        .border_color(theme.border_hairline)
        .bg(theme.surface)
        .flex()
        .items_center()
        .gap(px(8.))
        .child(div().flex_1().min_w_0().child(input))
        .when(is_append_copy, |el| {
            el.child(
                div()
                    .px(px(6.))
                    .py(px(2.))
                    .rounded(px(4.))
                    .bg(theme.accent_soft)
                    .text_color(theme.accent_strong)
                    .text_size(px(11.))
                    .child("+"),
            )
        })
        .when(!is_listening, |el| {
            el.child(
                div()
                    .px(px(6.))
                    .py(px(2.))
                    .rounded(px(4.))
                    .bg(theme.danger_bg)
                    .text_color(theme.danger)
                    .text_size(px(11.))
                    .child("PAUSED"),
            )
        })
        .when(loading, |el| {
            el.child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.text_3)
                    .child(strings.app_title),
            )
        })
}
