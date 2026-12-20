//! 主面板底部键盘提示栏（36px 定高，无已移除的 `Ctrl+K → Actions` 提示）。

use gpui::{div, prelude::*, px, App, IntoElement, MouseButton, Window};

use crate::i18n::PrimaryUiStrings;
use crate::theme::ThemeTokens;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionBarButton {
    ToggleLayout,
    OpenLanSync,
    OpenUpdates,
    OpenSettings,
}

pub fn render_action_bar(
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
    on_button: impl Fn(ActionBarButton, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let on_layout = on_button.clone();
    let on_sync = on_button.clone();
    let on_updates = on_button.clone();
    let on_settings = on_button;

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
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(util_button("Layout", theme, move |w, cx| {
                    on_layout(ActionBarButton::ToggleLayout, w, cx);
                }))
                .child(util_button("Sync", theme, move |w, cx| {
                    on_sync(ActionBarButton::OpenLanSync, w, cx);
                }))
                .child(util_button("Update", theme, move |w, cx| {
                    on_updates(ActionBarButton::OpenUpdates, w, cx);
                }))
                .child(util_button("Settings", theme, move |w, cx| {
                    on_settings(ActionBarButton::OpenSettings, w, cx);
                })),
        )
}

fn util_button(
    label: &'static str,
    theme: ThemeTokens,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .px(px(6.))
        .py(px(2.))
        .rounded(px(4.))
        .cursor_pointer()
        .bg(theme.surface_inset)
        .text_color(theme.text_2)
        .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
            on_click(window, cx);
        })
        .child(label)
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
