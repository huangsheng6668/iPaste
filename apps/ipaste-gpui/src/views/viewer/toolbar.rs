//! 查看器顶部工具栏（48px Hairline 工具条：类型徽标、标题、未保存徽章与可交互操作按钮）。

use gpui::{div, prelude::*, px, App, FontWeight, IntoElement, MouseButton, Window};
use ipaste_core::model::Language;

use crate::assets::icon;
use crate::i18n::PrimaryUiStrings;
use crate::theme::{mono_font_family, ThemeTokens, CONTROL_RADIUS};
use crate::viewer_state::ViewerState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewerToolbarAction {
    ZoomOut,
    ResetZoom,
    ZoomIn,
    RotateClockwise,
    Copy,
    Save,
    Close,
}

pub fn render_viewer_toolbar(
    state: &ViewerState,
    language: Language,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
    on_action: impl Fn(ViewerToolbarAction, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let zh = matches!(language, Language::System | Language::ZhCn);
    let title = state
        .loaded_item
        .as_ref()
        .and_then(|i| i.display_name.clone())
        .unwrap_or_else(|| strings.viewer_title.to_string());
    let clip_icon = match state
        .loaded_item
        .as_ref()
        .map(|i| i.clip_type.as_str())
        .unwrap_or("text")
    {
        "image" => "image",
        "link" => "globe",
        "color" => "palette",
        _ => "type",
    };

    let is_image = state
        .loaded_item
        .as_ref()
        .is_some_and(|i| i.clip_type == "image");

    let on_zoom_out = on_action.clone();
    let on_reset_zoom = on_action.clone();
    let on_zoom_in = on_action.clone();
    let on_rotate = on_action.clone();
    let on_copy = on_action.clone();
    let on_save = on_action.clone();
    let on_close = on_action;

    div()
        .w_full()
        .h(px(48.))
        .px(px(14.))
        .border_b_1()
        .border_color(theme.border_hairline)
        .bg(theme.surface)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .size(px(24.))
                        .rounded(px(5.))
                        .bg(theme.accent_soft)
                        .border_1()
                        .border_color(theme.border_accent)
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .child(icon(clip_icon, 13.0, theme.accent_strong)),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_1)
                        .child(title),
                )
                .when(state.is_dirty, |el| {
                    el.child(
                        div()
                            .px(px(7.))
                            .py(px(2.))
                            .rounded_full()
                            .border_1()
                            .border_color(theme.warning_border)
                            .bg(theme.warning_soft)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.warning_text)
                            .flex_shrink_0()
                            .child(if zh { "未保存" } else { "Unsaved" }),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .flex_shrink_0()
                .when(is_image, |el| {
                    let zoom_label = format!("{}%", state.zoom_percent);
                    let rotate_label = format!("{}°", state.rotation_degrees);
                    el.child(icon_toolbar_btn("zoom-out", theme, move |w, cx| {
                        on_zoom_out(ViewerToolbarAction::ZoomOut, w, cx);
                    }))
                    .child(
                        div()
                            .h(px(28.))
                            .min_w(px(48.))
                            .px(px(8.))
                            .rounded(px(CONTROL_RADIUS))
                            .border_1()
                            .border_color(theme.border_hairline)
                            .bg(theme.surface_inset)
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.surface_hover))
                            .flex()
                            .items_center()
                            .justify_center()
                            .font_family(mono_font_family())
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_1)
                            .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
                                cx.stop_propagation();
                                on_reset_zoom(ViewerToolbarAction::ResetZoom, window, cx);
                            })
                            .child(zoom_label),
                    )
                    .child(icon_toolbar_btn("zoom-in", theme, move |w, cx| {
                        on_zoom_in(ViewerToolbarAction::ZoomIn, w, cx);
                    }))
                    .child(
                        div()
                            .h(px(28.))
                            .px(px(8.))
                            .rounded(px(CONTROL_RADIUS))
                            .border_1()
                            .border_color(theme.border_hairline)
                            .bg(theme.surface_inset)
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.surface_hover))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .font_family(mono_font_family())
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_1)
                            .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
                                cx.stop_propagation();
                                on_rotate(ViewerToolbarAction::RotateClockwise, window, cx);
                            })
                            .child(icon("rotate-cw", 13.0, theme.text_1))
                            .child(rotate_label),
                    )
                })
                .child(toolbar_btn(
                    "copy",
                    strings.viewer_copy,
                    false,
                    theme,
                    move |w, cx| on_copy(ViewerToolbarAction::Copy, w, cx),
                ))
                .when(state.can_save(), |el| {
                    el.child(toolbar_btn(
                        "save",
                        strings.viewer_save,
                        state.is_dirty,
                        theme,
                        move |w, cx| on_save(ViewerToolbarAction::Save, w, cx),
                    ))
                })
                .child(
                    div()
                        .size(px(28.))
                        .rounded(px(CONTROL_RADIUS))
                        .cursor_pointer()
                        .hover(|s| s.bg(theme.surface_hover))
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
                            cx.stop_propagation();
                            on_close(ViewerToolbarAction::Close, window, cx);
                        })
                        .child(icon("x", 14.0, theme.text_2)),
                ),
        )
}

fn toolbar_btn(
    icon_name: &'static str,
    label: &'static str,
    primary: bool,
    theme: ThemeTokens,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let fg = if primary {
        theme.on_accent_fill
    } else {
        theme.text_1
    };
    let mut el = div()
        .debug_selector(move || icon_name.into())
        .h(px(28.))
        .px(px(10.))
        .rounded(px(CONTROL_RADIUS))
        .cursor_pointer()
        .flex()
        .items_center()
        .gap(px(5.))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg);

    if primary {
        el = el.bg(theme.accent_fill);
    } else {
        el = el
            .bg(theme.surface_inset)
            .border_1()
            .border_color(theme.border_hairline)
            .hover(|s| s.bg(theme.surface_hover));
    }

    el.on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
        cx.stop_propagation();
        on_click(window, cx);
    })
    .child(icon(icon_name, 13.0, fg))
    .child(label)
}

fn icon_toolbar_btn(
    icon_name: &'static str,
    theme: ThemeTokens,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .size(px(28.))
        .rounded(px(CONTROL_RADIUS))
        .border_1()
        .border_color(theme.border_hairline)
        .bg(theme.surface_inset)
        .cursor_pointer()
        .hover(|s| s.bg(theme.surface_hover))
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
            cx.stop_propagation();
            on_click(window, cx);
        })
        .child(icon(icon_name, 13.5, theme.text_1))
}
