//! 右侧实时检查器（Hairline Ledger 双栏：顶部操作栏 + 按类型定制的色块/链接/代码/文本预览 + 底部元数据账本）。

use gpui::{
    div, img, prelude::*, px, App, FontWeight, IntoElement, MouseButton, ObjectFit, Window,
};

use crate::assets::icon;
use crate::format::{
    clip_metric_text, color_hex_string, color_hsl_string, color_rgb_string, extract_hostname,
    format_relative_time, is_code_snippet, parse_hex_color, rgba_from_hex, truncate_preview_body,
};
use crate::image_util::resolve_image_file_path;
use crate::theme::{mono_font_family, ThemeTokens, CARD_RADIUS, CONTROL_RADIUS};
use crate::views::main_panel::clip_row::{clip_type_icon_name, ClipRowModel};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspectorAction {
    Copy,
    OpenViewer,
    Delete,
    Paste,
}

pub fn render_inspector(
    selected: Option<&ClipRowModel>,
    width_px: f32,
    zh: bool,
    theme: ThemeTokens,
    on_action: impl Fn(InspectorAction, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let Some(item) = selected else {
        return div()
            .w(px(width_px))
            .h_full()
            .flex_shrink_0()
            .border_l_1()
            .border_color(theme.border_hairline)
            .bg(theme.surface)
            .px(px(16.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .child(
                div()
                    .size(px(40.))
                    .rounded(px(CARD_RADIUS))
                    .bg(theme.surface_inset)
                    .border_1()
                    .border_color(theme.border_hairline)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("clipboard", 18.0, theme.text_3)),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_3)
                    .child(if zh {
                        "选中条目以预览详情"
                    } else {
                        "Select an item to inspect"
                    }),
            );
    };

    let on_copy = on_action.clone();
    let on_viewer = on_action.clone();
    let on_viewer_body = on_action.clone();
    let on_delete = on_action.clone();
    let on_paste = on_action;

    let swatch = if item.clip_type == "color" {
        rgba_from_hex(&item.full_text)
    } else {
        None
    };

    let header = div()
        .w_full()
        .h(px(44.))
        .px(px(12.))
        .border_b_1()
        .border_color(theme.border_hairline)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(7.))
                .child(
                    div()
                        .size(px(22.))
                        .rounded(px(5.))
                        .bg(theme.accent_soft)
                        .border_1()
                        .border_color(theme.border_accent)
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .child(if let Some(c) = swatch {
                            div()
                                .size(px(12.))
                                .rounded_full()
                                .bg(c)
                                .border_1()
                                .border_color(theme.border_strong)
                                .into_any_element()
                        } else {
                            icon(
                                clip_type_icon_name(&item.clip_type, &item.full_text),
                                12.0,
                                theme.accent_strong,
                            )
                            .into_any_element()
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .whitespace_nowrap()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_1)
                        .child(item.title.clone()),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(3.))
                .flex_shrink_0()
                .child(inspector_icon_btn("copy", false, theme, move |w, cx| {
                    on_copy(InspectorAction::Copy, w, cx);
                }))
                .child(inspector_icon_btn(
                    "maximize",
                    false,
                    theme,
                    move |w, cx| {
                        on_viewer(InspectorAction::OpenViewer, w, cx);
                    },
                ))
                .child(inspector_icon_btn("trash", false, theme, move |w, cx| {
                    on_delete(InspectorAction::Delete, w, cx);
                }))
                .child(inspector_icon_btn(
                    "corner-down-left",
                    true,
                    theme,
                    move |w, cx| {
                        on_paste(InspectorAction::Paste, w, cx);
                    },
                )),
        );

    let body = render_inspector_body(item, zh, theme, move |w, cx| {
        on_viewer_body(InspectorAction::OpenViewer, w, cx);
    });

    let type_label = match item.clip_type.as_str() {
        "image" => {
            if zh {
                "图片"
            } else {
                "Image"
            }
        }
        "link" => {
            if zh {
                "链接"
            } else {
                "Link"
            }
        }
        "color" => {
            if zh {
                "颜色"
            } else {
                "Color"
            }
        }
        _ if is_code_snippet(&item.clip_type, &item.full_text) => {
            if zh {
                "代码片段"
            } else {
                "Code"
            }
        }
        _ => {
            if zh {
                "纯文本"
            } else {
                "Plain Text"
            }
        }
    };
    let stats_val = if item.clip_type == "image" && !item.subtitle.trim().is_empty() {
        item.subtitle.clone()
    } else {
        clip_metric_text(&item.clip_type, &item.full_text, zh)
    };
    let time_val = format_relative_time(&item.timestamp, zh);

    let footer = div()
        .w_full()
        .px(px(12.))
        .py(px(9.))
        .border_t_1()
        .border_color(theme.border_hairline)
        .bg(theme.surface)
        .flex()
        .flex_col()
        .gap(px(5.))
        .child(meta_row(
            if zh { "类型" } else { "TYPE" },
            type_label,
            theme,
        ))
        .child(meta_row(
            if zh { "统计" } else { "SIZE" },
            &stats_val,
            theme,
        ))
        .child(meta_row(
            if zh { "捕获时间" } else { "CAPTURED" },
            &time_val,
            theme,
        ));

    div()
        .w(px(width_px))
        .h_full()
        .flex_shrink_0()
        .border_l_1()
        .border_color(theme.border_hairline)
        .bg(theme.surface)
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(header)
        .child(body)
        .child(footer)
}

fn render_inspector_body(
    item: &ClipRowModel,
    zh: bool,
    theme: ThemeTokens,
    on_open_viewer: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let mut wrap = div()
        .flex_1()
        .w_full()
        .min_h(px(0.))
        .p(px(12.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .overflow_hidden();

    if item.clip_type == "color" {
        if let Some((r, g, b)) = parse_hex_color(&item.full_text) {
            let swatch_color = rgba_from_hex(&item.full_text).unwrap_or(theme.accent);
            let hex_str = color_hex_string(r, g, b);
            let rgb_str = color_rgb_string(r, g, b);
            let hsl_str = color_hsl_string(r, g, b);
            wrap = wrap
                .child(
                    div()
                        .w_full()
                        .p(px(10.))
                        .rounded(px(CARD_RADIUS))
                        .border_1()
                        .border_color(theme.border_hairline)
                        .bg(theme.surface_code)
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            div()
                                .size(px(46.))
                                .rounded(px(CONTROL_RADIUS))
                                .bg(swatch_color)
                                .border_1()
                                .border_color(theme.border_strong)
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.))
                                .min_w_0()
                                .child(
                                    div()
                                        .font_family(mono_font_family())
                                        .text_size(px(15.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_1)
                                        .child(hex_str.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(theme.text_3)
                                        .child(if zh { "色值样本" } else { "Color Swatch" }),
                                ),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .rounded(px(CONTROL_RADIUS))
                        .border_1()
                        .border_color(theme.border_hairline)
                        .bg(theme.surface)
                        .flex()
                        .flex_col()
                        .overflow_hidden()
                        .child(color_matrix_row("HEX", &hex_str, true, theme))
                        .child(color_matrix_row("RGB", &rgb_str, true, theme))
                        .child(color_matrix_row("HSL", &hsl_str, false, theme)),
                );
            return wrap;
        }
    }

    if item.clip_type == "link" {
        let host = extract_hostname(&item.full_text);
        wrap = wrap.child(
            div()
                .w_full()
                .rounded(px(CONTROL_RADIUS))
                .border_1()
                .border_color(theme.border_hairline)
                .bg(theme.surface_code)
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(
                    div()
                        .w_full()
                        .px(px(10.))
                        .py(px(8.))
                        .border_b_1()
                        .border_color(theme.border_hairline)
                        .bg(theme.surface_inset)
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(icon("globe", 13.0, theme.accent_strong))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_1)
                                .child(host),
                        ),
                )
                .child(
                    div()
                        .p(px(10.))
                        .font_family(mono_font_family())
                        .text_size(px(11.5))
                        .line_height(px(17.))
                        .text_color(theme.accent_strong)
                        .child(truncate_preview_body(&item.full_text, 400)),
                ),
        );
        return wrap;
    }

    if item.clip_type == "image" {
        let image_path = resolve_image_file_path(&item.full_text);
        let fallback_path_text = item.full_text.clone();
        let stage_bg = theme.surface_code;
        let preview_stage = if let Some(path) = image_path {
            let fallback_text_color = theme.text_3;
            let fallback_icon_color = theme.text_3;
            let fallback_msg = if zh {
                "图片文件不存在或无法解码"
            } else {
                "Image file missing or unreadable"
            };
            div()
                .relative()
                .flex_1()
                .w_full()
                .min_h(px(0.))
                .overflow_hidden()
                .bg(stage_bg)
                .p(px(8.))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    img(path)
                        .size_full()
                        .object_fit(ObjectFit::Contain)
                        .with_fallback(move || {
                            div()
                                .size_full()
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap(px(6.))
                                .p(px(12.))
                                .child(icon("image", 24.0, fallback_icon_color))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(fallback_text_color)
                                        .child(fallback_msg),
                                )
                                .child(
                                    div()
                                        .max_w_full()
                                        .truncate()
                                        .font_family(mono_font_family())
                                        .text_size(px(10.5))
                                        .text_color(fallback_text_color)
                                        .child(fallback_path_text.clone()),
                                )
                                .into_any_element()
                        }),
                )
                .into_any_element()
        } else {
            div()
                .flex_1()
                .w_full()
                .min_h(px(0.))
                .p(px(16.))
                .bg(stage_bg)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .child(icon("image", 24.0, theme.text_3))
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_2)
                        .child(if zh {
                            "缺少图片文件路径"
                        } else {
                            "Missing image file path"
                        }),
                )
                .into_any_element()
        };

        let dim_label = if !item.subtitle.trim().is_empty() {
            item.subtitle.clone()
        } else if zh {
            "图片".to_string()
        } else {
            "Image".to_string()
        };

        wrap = wrap.child(
            div()
                .flex_1()
                .w_full()
                .min_h(px(0.))
                .rounded(px(CONTROL_RADIUS))
                .border_1()
                .border_color(theme.border_hairline)
                .bg(theme.surface_code)
                .overflow_hidden()
                .cursor_pointer()
                .hover(|s| s.border_color(theme.border_accent))
                .flex()
                .flex_col()
                .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
                    cx.stop_propagation();
                    on_open_viewer(window, cx);
                })
                .child(preview_stage)
                .child(
                    div()
                        .w_full()
                        .h(px(28.))
                        .flex_shrink_0()
                        .px(px(10.))
                        .border_t_1()
                        .border_color(theme.border_hairline)
                        .bg(theme.surface_inset)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.))
                        .child(
                            div()
                                .truncate()
                                .font_family(mono_font_family())
                                .text_size(px(10.5))
                                .text_color(theme.text_2)
                                .child(dim_label),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(10.5))
                                .text_color(theme.accent_strong)
                                .child(if zh {
                                    "点击或 Space 放大"
                                } else {
                                    "Click or Space"
                                }),
                        ),
                ),
        );
        return wrap;
    }

    // 文本 / 代码井
    let is_code = is_code_snippet(&item.clip_type, &item.full_text);
    let chars = item.full_text.chars().count();
    let well_header = div()
        .w_full()
        .h(px(28.))
        .px(px(10.))
        .border_b_1()
        .border_color(theme.border_hairline)
        .bg(theme.surface_inset)
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .child(icon(
                    if is_code { "code" } else { "type" },
                    12.0,
                    theme.text_3,
                ))
                .child(
                    div()
                        .text_size(px(11.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_2)
                        .child(if is_code {
                            if zh {
                                "代码片段"
                            } else {
                                "Code"
                            }
                        } else if zh {
                            "纯文本"
                        } else {
                            "Plain Text"
                        }),
                ),
        )
        .child(
            div()
                .font_family(mono_font_family())
                .text_size(px(10.))
                .text_color(theme.text_3)
                .child(if zh {
                    format!("{chars} 字符")
                } else {
                    format!("{chars} chars")
                }),
        );

    let mut body_text = div()
        .flex_1()
        .w_full()
        .min_h(px(0.))
        .p(px(10.))
        .text_size(px(if is_code { 11.5 } else { 12.5 }))
        .line_height(px(18.))
        .text_color(theme.text_1)
        .overflow_hidden();

    if is_code {
        body_text = body_text.font_family(mono_font_family());
    }

    wrap.child(
        div()
            .flex_1()
            .w_full()
            .min_h(px(0.))
            .rounded(px(CONTROL_RADIUS))
            .border_1()
            .border_color(theme.border_hairline)
            .bg(theme.surface_code)
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(well_header)
            .child(body_text.child(truncate_preview_body(&item.full_text, 640))),
    )
}

fn inspector_icon_btn(
    icon_name: &'static str,
    primary: bool,
    theme: ThemeTokens,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let fg = if primary {
        theme.on_accent_fill
    } else {
        theme.text_2
    };
    let mut el = div()
        .size(px(24.))
        .rounded(px(5.))
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0();

    if primary {
        el = el.bg(theme.accent_fill);
    } else {
        el = el.hover(|s| s.bg(theme.surface_hover));
    }

    el.on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
        cx.stop_propagation();
        on_click(window, cx);
    })
    .child(icon(icon_name, 13.0, fg))
}

fn color_matrix_row(
    label: &'static str,
    value: &str,
    with_border: bool,
    theme: ThemeTokens,
) -> impl IntoElement {
    div()
        .w_full()
        .px(px(10.))
        .py(px(7.))
        .when(with_border, |el| {
            el.border_b_1().border_color(theme.border_hairline)
        })
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(
            div()
                .font_family(mono_font_family())
                .text_size(px(10.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_3)
                .child(label),
        )
        .child(
            div()
                .font_family(mono_font_family())
                .text_size(px(11.5))
                .text_color(theme.text_1)
                .child(value.to_string()),
        )
}

fn meta_row(label: &str, value: &str, theme: ThemeTokens) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(
            div()
                .text_size(px(10.5))
                .text_color(theme.text_3)
                .child(label.to_string()),
        )
        .child(
            div()
                .truncate()
                .font_family(mono_font_family())
                .text_size(px(11.))
                .text_color(theme.text_2)
                .child(value.to_string()),
        )
}
