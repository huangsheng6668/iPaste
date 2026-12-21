//! 单条平铺账本行（Hairline Ledger：50px 定高 + 独立 2px 青绿脊线 + 类型图标井/色块 + 单行截断标题 + 等宽元信息）。

use gpui::{div, prelude::*, px, App, Div, FontWeight, IntoElement, MouseButton, Window};

use crate::assets::icon;
use crate::format::{clip_metric_text, format_relative_time, is_code_snippet, rgba_from_hex};
use crate::theme::{mono_font_family, ThemeTokens, ROW_HEIGHT, SPINE_WIDTH};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipRowModel {
    pub id: String,
    pub clip_type: String,
    pub title: String,
    pub subtitle: String,
    pub full_text: String,
    pub timestamp: String,
    pub is_pinned: bool,
}

pub fn clip_type_icon_name(clip_type: &str, full_text: &str) -> &'static str {
    match clip_type {
        "image" => "image",
        "link" => "globe",
        "color" => "palette",
        _ if is_code_snippet(clip_type, full_text) => "code",
        _ => "type",
    }
}

pub fn render_clip_row(
    row: &ClipRowModel,
    selected: bool,
    zh: bool,
    theme: ThemeTokens,
    on_paste: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    let metric = clip_metric_text(&row.clip_type, &row.full_text, zh);
    let rel_time = format_relative_time(&row.timestamp, zh);
    let meta_line = if rel_time.is_empty() {
        metric
    } else {
        format!("{metric} · {rel_time}")
    };

    let swatch = if row.clip_type == "color" {
        rgba_from_hex(&row.full_text)
    } else {
        None
    };

    let type_badge = div()
        .size(px(26.))
        .rounded(px(5.))
        .border_1()
        .border_color(if selected {
            theme.border_accent
        } else {
            theme.border_soft
        })
        .bg(if selected {
            theme.accent_soft
        } else {
            theme.surface_inset
        })
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .child(if let Some(color) = swatch {
            div()
                .size(px(14.))
                .rounded_full()
                .bg(color)
                .border_1()
                .border_color(theme.border_strong)
                .into_any_element()
        } else {
            icon(
                clip_type_icon_name(&row.clip_type, &row.full_text),
                13.5,
                if selected {
                    theme.accent_strong
                } else {
                    theme.text_2
                },
            )
            .into_any_element()
        });

    let base_bg = if selected {
        theme.row_selected
    } else {
        theme.surface
    };
    let hover_bg = if selected {
        theme.row_selected
    } else {
        theme.surface_hover
    };

    div()
        .relative()
        .w_full()
        .h(px(ROW_HEIGHT))
        .flex_shrink_0()
        .cursor_pointer()
        .border_b_1()
        .border_color(theme.border_hairline)
        .bg(base_bg)
        .hover(move |s| s.bg(hover_bg))
        // 独立 2px 左侧青绿激活脊线（避免被 border_color 覆写为灰色）
        .when(selected, |el| {
            el.child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(SPINE_WIDTH))
                    .bg(theme.accent),
            )
        })
        .child(
            div()
                .size_full()
                .pl(px(12.))
                .pr(px(10.))
                .flex()
                .items_center()
                .gap(px(10.))
                .overflow_hidden()
                .child(type_badge)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .justify_center()
                        .gap(px(2.))
                        .overflow_hidden()
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .min_w_0()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .whitespace_nowrap()
                                        .text_size(px(13.))
                                        .line_height(px(18.))
                                        .font_weight(if selected {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        })
                                        .text_color(theme.text_1)
                                        .child(row.title.clone()),
                                )
                                .when(row.is_pinned, |title_row| {
                                    title_row.child(icon("pin", 11.0, theme.accent))
                                }),
                        )
                        .child(
                            div()
                                .w_full()
                                .truncate()
                                .whitespace_nowrap()
                                .font_family(mono_font_family())
                                .text_size(px(11.))
                                .line_height(px(14.))
                                .text_color(if selected { theme.text_2 } else { theme.text_3 })
                                .child(meta_line),
                        ),
                )
                .when(selected, |content| {
                    content.child(
                        div()
                            .h(px(22.))
                            .px(px(7.))
                            .rounded(px(4.))
                            .bg(theme.accent_fill)
                            .text_color(theme.on_accent_fill)
                            .flex()
                            .items_center()
                            .gap(px(3.))
                            .flex_shrink_0()
                            .cursor_pointer()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
                                cx.stop_propagation();
                                on_paste(window, cx);
                            })
                            .child(icon("corner-down-left", 10.5, theme.on_accent_fill))
                            .child(if zh { "粘贴" } else { "Paste" }),
                    )
                }),
        )
}
