//! 主面板底部键盘提示栏（36px 定高，无已移除的 `Ctrl+K → Actions` 提示）。

use gpui::{div, prelude::*, px, IntoElement};

use crate::i18n::PrimaryUiStrings;
use crate::theme::ThemeTokens;

pub fn render_action_bar(strings: PrimaryUiStrings, theme: ThemeTokens) -> impl IntoElement {
    div()
        .w_full()
        .h(px(36.))
        .px(px(12.))
        .border_t_1()
        .border_color(theme.border_hairline)
        .bg(theme.surface)
        .flex()
        .items_center()
        .justify_between()
        .text_size(px(11.))
        .text_color(theme.text_2)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(hint_item("↵", strings.hint_paste, true, theme))
                .child(hint_item("Space", strings.hint_preview, false, theme))
                .child(hint_item("C", strings.hint_copy, false, theme))
                .child(hint_item("Del", strings.hint_delete, false, theme)),
        )
}

fn hint_item(
    key: &'static str,
    label: &'static str,
    primary: bool,
    theme: ThemeTokens,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .child(
            div()
                .px(px(5.))
                .py(px(1.))
                .rounded(px(3.))
                .bg(if primary {
                    theme.accent_soft
                } else {
                    theme.surface_inset
                })
                .text_color(if primary {
                    theme.accent_strong
                } else {
                    theme.text_2
                })
                .child(key),
        )
        .child(label)
}
