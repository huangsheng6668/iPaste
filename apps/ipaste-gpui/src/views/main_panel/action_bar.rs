//! 主面板底部键盘提示和当前记录的置顶操作。

use gpui::{div, prelude::*, px, App, FontWeight, IntoElement, MouseButton, Window};

use crate::format::primary_mod_label;
use crate::i18n::PrimaryUiStrings;
use crate::theme::{mono_font_family, ThemeTokens};

pub fn render_action_bar(
    strings: PrimaryUiStrings,
    zh: bool,
    theme: ThemeTokens,
    width: f32,
    pinned: Option<bool>,
    on_pin: impl Fn(&mut Window, &mut App) + 'static,
    on_send: impl Fn(&mut Window, &mut App) + 'static,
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
                .gap(px(8.))
                .child(hint_item("↵", strings.hint_paste, true, theme))
                .child(hint_item(&copy_key, strings.hint_copy, false, theme))
                .when(width >= 480., |row| {
                    row.child(hint_item("Space", strings.hint_preview, false, theme))
                })
                .when(width >= 540., |row| {
                    row.child(hint_item("Del", strings.hint_delete, false, theme))
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .flex_shrink_0()
                .when(width >= 700., |row| {
                    row.child(hint_item(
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
                    ))
                })
                .when_some(pinned, |row, pinned| {
                    let label = match (pinned, zh) {
                        (true, true) => "取消置顶",
                        (false, true) => "置顶",
                        (true, false) => "Unpin",
                        (false, false) => "Pin",
                    };
                    row.child(
                        div()
                            .debug_selector(|| "panel-send".into())
                            .h(px(26.))
                            .px(px(8.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .text_size(px(12.))
                            .text_color(theme.text_2)
                            .bg(theme.surface_inset)
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.surface_hover))
                            .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                                cx.stop_propagation();
                                on_send(w, cx);
                            })
                            .child(if zh { "发送…" } else { "Send…" }),
                    )
                    .child(
                        div()
                            .debug_selector(|| "panel-pin".into())
                            .h(px(26.))
                            .px(px(6.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .bg(if pinned {
                                theme.accent_soft
                            } else {
                                theme.surface_inset
                            })
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.surface_hover))
                            .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                                cx.stop_propagation();
                                on_pin(w, cx);
                            })
                            .child(hint_item(
                                &format!("{}+P", primary_mod_label()),
                                label,
                                pinned,
                                theme,
                            )),
                    )
                }),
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
