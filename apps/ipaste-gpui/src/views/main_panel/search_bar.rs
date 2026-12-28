//! 主面板顶部搜索栏（Hairline Ledger 统一顶栏第 1 行：品牌徽标 + 内凹搜索胶囊 + 静谧图标操作区）。

use gpui::{div, prelude::*, px, App, Entity, FontWeight, IntoElement, MouseButton, Window};
use ipaste_core::model::PanelLayout;

use crate::assets::icon;
use crate::format::primary_mod_label;
use crate::text_input::TextInputWindow;
use crate::theme::{mono_font_family, ThemeTokens, CONTROL_RADIUS};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchBarAction {
    ClearSearch,
    ToggleCapture,
    ToggleAppendCopy,
    ToggleTheme,
    ToggleLayout,
    OpenLanSync,
    OpenUpdates,
    OpenSettings,
}

pub struct SearchBarState {
    pub input: Entity<TextInputWindow>,
    pub has_query: bool,
    pub is_focused: bool,
    pub is_append_copy: bool,
    pub is_listening: bool,
    pub loading: bool,
    pub layout: PanelLayout,
    pub zh: bool,
}

pub fn render_search_bar(
    state: SearchBarState,
    theme: ThemeTokens,
    on_action: impl Fn(SearchBarAction, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let on_clear = on_action.clone();
    let on_append = on_action.clone();
    let on_capture = on_action.clone();
    let on_theme = on_action.clone();
    let on_layout = on_action.clone();
    let on_sync = on_action.clone();
    let on_update = on_action.clone();
    let on_settings = on_action;

    let search_shortcut = format!("{}+F", primary_mod_label());

    div()
        .w_full()
        .px(px(12.))
        .pt(px(10.))
        .pb(px(8.))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .debug_selector(|| "panel-capture".into())
                .px(px(7.))
                .h(px(26.))
                .rounded(px(CONTROL_RADIUS))
                .bg(if state.is_listening {
                    theme.accent_soft
                } else {
                    theme.danger_bg
                })
                .text_color(if state.is_listening {
                    theme.accent_strong
                } else {
                    theme.danger
                })
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(4.))
                .flex_shrink_0()
                .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                    cx.stop_propagation();
                    on_capture(SearchBarAction::ToggleCapture, w, cx);
                })
                .child(match (state.is_listening, state.zh) {
                    (true, true) => "暂停捕获",
                    (false, true) => "恢复捕获",
                    (true, false) => "Pause",
                    (false, false) => "Resume",
                }),
        )
        // 内凹搜索胶囊（聚焦时亮起青绿发丝线边框与纯白/深灰表面）
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h(px(34.))
                .px(px(9.))
                .rounded(px(CONTROL_RADIUS))
                .border_1()
                .border_color(if state.is_focused {
                    theme.accent
                } else {
                    theme.border_hairline
                })
                .bg(if state.is_focused {
                    theme.surface
                } else {
                    theme.surface_inset
                })
                .flex()
                .items_center()
                .gap(px(7.))
                .child(icon(
                    if state.loading {
                        "refresh-cw"
                    } else {
                        "search"
                    },
                    14.0,
                    if state.is_focused {
                        theme.accent
                    } else {
                        theme.text_3
                    },
                ))
                .child(div().flex_1().min_w_0().child(state.input))
                .when(state.has_query, |el| {
                    el.child(
                        div()
                            .size(px(18.))
                            .rounded_full()
                            .cursor_pointer()
                            .bg(theme.surface_hover)
                            .hover(|s| s.bg(theme.border_hairline))
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_shrink_0()
                            .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
                                cx.stop_propagation();
                                on_clear(SearchBarAction::ClearSearch, window, cx);
                            })
                            .child(icon("x", 11.0, theme.text_2)),
                    )
                })
                .when(!state.has_query && !state.is_focused, |el| {
                    el.child(
                        div()
                            .px(px(5.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .border_1()
                            .border_color(theme.border_hairline)
                            .bg(theme.surface)
                            .font_family(mono_font_family())
                            .text_size(px(10.))
                            .text_color(theme.text_faint)
                            .flex_shrink_0()
                            .child(search_shortcut),
                    )
                }),
        )
        // 右侧静谧工具图标组
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(2.))
                .flex_shrink_0()
                .when(state.is_listening, |row| {
                    row.child(toolbar_icon_btn(
                        "clipboard-plus",
                        state.is_append_copy,
                        theme,
                        move |w, cx| on_append(SearchBarAction::ToggleAppendCopy, w, cx),
                    ))
                })
                .child(toolbar_icon_btn(
                    if theme.is_dark { "sun" } else { "moon" },
                    false,
                    theme,
                    move |w, cx| on_theme(SearchBarAction::ToggleTheme, w, cx),
                ))
                .child(toolbar_icon_btn(
                    "columns",
                    state.layout == PanelLayout::Side,
                    theme,
                    move |w, cx| on_layout(SearchBarAction::ToggleLayout, w, cx),
                ))
                .child(toolbar_icon_btn("wifi", false, theme, move |w, cx| {
                    on_sync(SearchBarAction::OpenLanSync, w, cx)
                }))
                .child(toolbar_icon_btn("download", false, theme, move |w, cx| {
                    on_update(SearchBarAction::OpenUpdates, w, cx)
                }))
                .child(
                    div()
                        .w(px(1.))
                        .h(px(14.))
                        .mx(px(3.))
                        .bg(theme.border_hairline),
                )
                .child(toolbar_icon_btn("settings", false, theme, move |w, cx| {
                    on_settings(SearchBarAction::OpenSettings, w, cx)
                })),
        )
}

fn toolbar_icon_btn(
    icon_name: &'static str,
    active: bool,
    theme: ThemeTokens,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let icon_color = if active {
        theme.accent_strong
    } else {
        theme.text_2
    };
    let mut el = div()
        .size(px(28.))
        .rounded(px(CONTROL_RADIUS))
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0();

    if active {
        el = el
            .bg(theme.accent_soft)
            .border_1()
            .border_color(theme.border_accent)
            .hover(|s| s.bg(theme.accent_soft_2));
    } else {
        el = el.hover(|s| s.bg(theme.surface_hover));
    }

    el.on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
        cx.stop_propagation();
        on_click(window, cx);
    })
    .child(icon(icon_name, 14.5, icon_color))
}
