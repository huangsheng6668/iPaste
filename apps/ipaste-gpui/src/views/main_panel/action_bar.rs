//! 主面板底部键盘提示栏（36px 定高 Hairline Ledger 物理微键帽，无冗余文本按钮）。

use gpui::{div, prelude::*, px, FontWeight, IntoElement};

use crate::format::primary_mod_label;
use crate::i18n::PrimaryUiStrings;
use crate::theme::{mono_font_family, ThemeTokens};

pub fn render_action_bar(
    strings: PrimaryUiStrings,
    zh: bool,
    theme: ThemeTokens,
) -> impl IntoElement {
    let copy_key = format!("{}+C", primary_mod_label());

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
        .gap(px(8.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(hint_item("↵", strings.hint_paste, true, theme))
                .child(hint_item(&copy_key, strings.hint_copy, false, theme))
                .child(hint_item("Space", strings.hint_preview, false, theme))
                .child(hint_item("Del", strings.hint_delete, false, theme)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .flex_shrink_0()
                .child(hint_item(
                    "Tab",
                    if zh { "切换" } else { "Switch" },
                    false,
                    theme,
                ))
                .child(hint_item(
                    "Esc",
                    if zh { "关闭" } else { "Close" },
                    false,
                    theme,
                )),
        )
}

fn hint_item(key: &str, label: &str, primary: bool, theme: ThemeTokens) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(5.))
        .flex_shrink_0()
        .child(
            div()
                .h(px(18.))
                .px(px(5.))
                .rounded(px(4.))
                .border_1()
                .border_color(if primary {
                    theme.border_accent
                } else {
                    theme.border_hairline
                })
                .bg(if primary {
                    theme.accent_soft
                } else {
                    theme.surface_inset
                })
                .flex()
                .items_center()
                .justify_center()
                .font_family(mono_font_family())
                .text_size(px(10.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if primary {
                    theme.accent_strong
                } else {
                    theme.text_2
                })
                .child(key.to_string()),
        )
        .child(
            div()
                .text_size(px(11.))
                .text_color(if primary { theme.text_1 } else { theme.text_3 })
                .font_weight(if primary {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                })
                .child(label.to_string()),
        )
}
