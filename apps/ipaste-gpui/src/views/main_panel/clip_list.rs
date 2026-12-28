//! 虚拟化剪贴板列表：修复 overscan 顶部偏移裁切，提供平滑滚轮滚动、可见滚动条与翻页/加载更多控制栏。

use std::ops::Range;

use gpui::{
    canvas, div, prelude::*, px, App, FontWeight, MouseButton, ScrollDelta, ScrollWheelEvent,
    Window,
};

use crate::assets::icon;
use crate::i18n::PrimaryUiStrings;
use crate::theme::{mono_font_family, ThemeTokens, CARD_RADIUS, CONTROL_RADIUS, ROW_HEIGHT};
use crate::views::main_panel::clip_row::{render_clip_row, ClipRowModel};

/// 计算虚拟列表可视切片范围（含上下各 `overscan` 行预取），确保超大列表不构造离屏视图。
pub fn visible_window_range(
    total_rows: usize,
    scroll_anchor: usize,
    viewport_height_px: f32,
    overscan: usize,
) -> Range<usize> {
    if total_rows == 0 {
        return 0..0;
    }
    let visible_count = ((viewport_height_px / ROW_HEIGHT).ceil() as usize).max(1);
    let start = scroll_anchor.saturating_sub(overscan).min(total_rows);
    let end = (scroll_anchor + visible_count + overscan).min(total_rows);
    start..end
}

/// 计算虚拟切片顶部 overscan 偏移像素（负值上移），确保 `rows[scroll_anchor]` 精准贴齐视口顶部。
pub fn overscan_top_offset_px(scroll_anchor: usize, range_start: usize) -> f32 {
    -(scroll_anchor.saturating_sub(range_start) as f32) * ROW_HEIGHT
}

#[derive(Debug, Clone, Copy)]
pub struct ClipListViewport {
    pub scroll_anchor: usize,
    pub height_px: f32,
    pub total_count: usize,
    pub has_more: bool,
    pub loading_more: bool,
    pub has_search: bool,
    pub zh: bool,
}

#[derive(Debug, Clone)]
pub enum ClipListAction {
    Select(String),
    Activate(String),
    ScrollRows(isize),
    PageUp,
    PageDown,
    LoadMore,
    ViewportResized(f32),
}

pub fn render_clip_list<'a>(
    loaded_count: usize,
    row_at: impl FnMut(usize) -> Option<ClipRowModel<'a>>,
    selected_id: Option<&str>,
    viewport: ClipListViewport,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
    on_action: impl Fn(ClipListAction, &mut Window, &mut App) + Clone + 'static,
) -> (gpui::Div, usize) {
    let has_search = viewport.has_search;
    let zh = viewport.zh;
    if loaded_count == 0 {
        let empty_title = if has_search {
            strings.empty_search
        } else {
            strings.empty_history
        };
        let empty_hint = if has_search {
            if zh {
                "按 Esc 清除关键词，或切换类型筛选"
            } else {
                "Press Esc to clear filter or switch category"
            }
        } else if zh {
            "复制文本、代码、链接或图片后会自动出现在这里"
        } else {
            "Copy text, code, links, or images to see them here"
        };
        let empty_view = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(theme.surface)
            .px(px(24.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .child(
                div()
                    .size(px(44.))
                    .rounded(px(CARD_RADIUS))
                    .bg(theme.surface_inset)
                    .border_1()
                    .border_color(theme.border_hairline)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(
                        if has_search { "search" } else { "clipboard" },
                        20.0,
                        theme.text_3,
                    )),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_2)
                    .child(empty_title),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.text_3)
                    .child(empty_hint),
            );
        return (empty_view, 0);
    }

    let visible_rows = ((viewport.height_px / ROW_HEIGHT).floor() as usize).max(1);
    let max_anchor = loaded_count.saturating_sub(visible_rows);
    let clamped_anchor = viewport.scroll_anchor.min(max_anchor);
    let range = visible_window_range(loaded_count, clamped_anchor, viewport.height_px, 0);
    let rendered_count = range.len();

    let prev_height = viewport.height_px;
    let on_measure = on_action.clone();
    let on_wheel = on_action.clone();
    let on_track_up = on_action.clone();
    let on_track_down = on_action.clone();
    let on_btn_up = on_action.clone();
    let on_btn_down = on_action.clone();
    let on_load_more = on_action.clone();

    let rows_inner = div()
        .absolute()
        .top_0()
        .left_0()
        .right_0()
        .flex()
        .flex_col()
        .children(range.filter_map(row_at).map(|row| {
            let is_selected = selected_id == Some(row.id);
            let row_id = row.id.to_owned();
            let paste_id = row.id.to_owned();
            let on_click = on_action.clone();
            let on_paste = on_action.clone();
            render_clip_row(&row, is_selected, zh, theme, move |window, cx| {
                on_paste(ClipListAction::Activate(paste_id.clone()), window, cx);
            })
            .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                if ev.click_count >= 2 {
                    on_click(ClipListAction::Activate(row_id.clone()), window, cx);
                } else {
                    on_click(ClipListAction::Select(row_id.clone()), window, cx);
                }
            })
        }));

    let rows_viewport = div()
        .relative()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .h_full()
        .overflow_hidden()
        // 测量真实视口高度（置于行列表之前避免遮挡命中区，通过 defer 避免在 paint 内 notify）
        .child(
            canvas(
                |bounds, _window, _cx| f32::from(bounds.size.height),
                move |_bounds, measured_h, window, cx| {
                    if measured_h >= ROW_HEIGHT && (measured_h - prev_height).abs() >= 2.0 {
                        let cb = on_measure.clone();
                        window.defer(cx, move |window, cx| {
                            cb(ClipListAction::ViewportResized(measured_h), window, cx);
                        });
                    }
                },
            )
            .absolute()
            .inset_0()
            .size_full(),
        )
        .child(rows_inner);

    let display_total = viewport.total_count.max(loaded_count);
    let show_scrollbar = loaded_count > visible_rows || viewport.has_more;

    let mut list_body = div()
        .flex_1()
        .w_full()
        .min_h(px(0.))
        .flex()
        .flex_row()
        .overflow_hidden()
        .child(rows_viewport);

    if show_scrollbar {
        let effective_total = if viewport.has_more {
            display_total
        } else {
            loaded_count
        };
        let track_h = (viewport.height_px - 8.0).max(24.0);
        let thumb_h =
            (track_h * (visible_rows as f32 / effective_total.max(1) as f32)).clamp(24.0, track_h);
        let total_max_anchor = effective_total.saturating_sub(visible_rows);
        let anchor_ratio = if total_max_anchor == 0 {
            0.0
        } else {
            (clamped_anchor as f32 / total_max_anchor as f32).clamp(0.0, 1.0)
        };
        let max_thumb_travel = (track_h - thumb_h).max(0.0);
        let thumb_top = (max_thumb_travel * anchor_ratio).clamp(0.0, max_thumb_travel);

        let scrollbar = div()
            .w(px(10.))
            .h_full()
            .flex_shrink_0()
            .py(px(4.))
            .border_l_1()
            .border_color(theme.border_hairline)
            .bg(theme.surface_inset)
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .w_full()
                    .h(px(thumb_top))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
                        cx.stop_propagation();
                        on_track_up(ClipListAction::PageUp, window, cx);
                    }),
            )
            .child(
                div()
                    .w(px(4.))
                    .h(px(thumb_h))
                    .rounded_full()
                    .bg(theme.border_strong),
            )
            .child(div().w_full().flex_1().cursor_pointer().on_mouse_down(
                MouseButton::Left,
                move |_ev, window, cx| {
                    cx.stop_propagation();
                    on_track_down(ClipListAction::PageDown, window, cx);
                },
            ));

        list_body = list_body.child(scrollbar);
    }

    let first_num = (clamped_anchor + 1).min(loaded_count);
    let last_num = (clamped_anchor + visible_rows).min(loaded_count);
    let range_text = if zh {
        format!("{first_num}–{last_num} / 共 {display_total} 条")
    } else {
        format!("{first_num}–{last_num} / {display_total}")
    };

    let can_page_up = clamped_anchor > 0;
    let can_page_down = clamped_anchor < max_anchor || viewport.has_more;
    let show_pager = can_page_up || can_page_down || viewport.has_more || viewport.loading_more;

    let footer = div()
        .w_full()
        .h(px(28.))
        .flex_shrink_0()
        .px(px(8.))
        .border_t_1()
        .border_color(theme.border_hairline)
        .bg(theme.surface_inset)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(4.))
        .overflow_hidden()
        .child(
            div()
                .truncate()
                .font_family(mono_font_family())
                .text_size(px(10.5))
                .text_color(theme.text_3)
                .child(range_text),
        )
        .when(show_pager, |el| {
            let up_fg = if can_page_up {
                theme.text_2
            } else {
                theme.text_3
            };
            let down_fg = if can_page_down {
                theme.text_2
            } else {
                theme.text_3
            };

            let up_btn = div()
                .h(px(20.))
                .px(px(5.))
                .rounded(px(CONTROL_RADIUS))
                .border_1()
                .border_color(theme.border_hairline)
                .bg(theme.surface)
                .flex()
                .items_center()
                .gap(px(2.))
                .flex_shrink_0()
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(up_fg)
                .when(can_page_up, |b| {
                    let hover_bg = theme.surface_hover;
                    b.cursor_pointer()
                        .hover(move |s| s.bg(hover_bg).text_color(theme.text_1))
                        .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
                            cx.stop_propagation();
                            on_btn_up(ClipListAction::PageUp, window, cx);
                        })
                })
                .child(icon("chevron-up", 11.0, up_fg))
                .child(if zh { "上一页" } else { "Prev" });

            let down_btn = div()
                .h(px(20.))
                .px(px(5.))
                .rounded(px(CONTROL_RADIUS))
                .border_1()
                .border_color(theme.border_hairline)
                .bg(theme.surface)
                .flex()
                .items_center()
                .gap(px(2.))
                .flex_shrink_0()
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(down_fg)
                .when(can_page_down, |b| {
                    let hover_bg = theme.surface_hover;
                    b.cursor_pointer()
                        .hover(move |s| s.bg(hover_bg).text_color(theme.text_1))
                        .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
                            cx.stop_propagation();
                            on_btn_down(ClipListAction::PageDown, window, cx);
                        })
                })
                .child(icon("chevron-down", 11.0, down_fg))
                .child(if zh { "下一页" } else { "Next" });

            el.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .flex_shrink_0()
                    .child(up_btn)
                    .child(down_btn)
                    .when(viewport.loading_more, |row| {
                        row.child(
                            div()
                                .px(px(4.))
                                .font_family(mono_font_family())
                                .text_size(px(10.5))
                                .text_color(theme.text_3)
                                .child(if zh { "加载中…" } else { "Loading…" }),
                        )
                    })
                    .when(!viewport.loading_more && viewport.has_more, |row| {
                        row.child(
                            div()
                                .h(px(20.))
                                .px(px(6.))
                                .rounded(px(CONTROL_RADIUS))
                                .border_1()
                                .border_color(theme.border_accent)
                                .bg(theme.accent_soft)
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .flex_shrink_0()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.accent_strong)
                                .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
                                    cx.stop_propagation();
                                    on_load_more(ClipListAction::LoadMore, window, cx);
                                })
                                .child(if zh { "加载更多" } else { "More" }),
                        )
                    }),
            )
        });

    let list_view = div()
        .debug_selector(|| "panel-list".into())
        .flex_1()
        .min_w_0()
        .h_full()
        .bg(theme.surface)
        .flex()
        .flex_col()
        .overflow_hidden()
        .on_scroll_wheel(move |ev: &ScrollWheelEvent, window, cx| {
            let delta_rows = match ev.delta {
                ScrollDelta::Lines(pt) => {
                    if pt.y.abs() < 0.01 {
                        0
                    } else {
                        let rounded = (-pt.y).round() as isize;
                        if rounded == 0 {
                            if pt.y > 0.0 {
                                -1
                            } else {
                                1
                            }
                        } else {
                            rounded.clamp(-6, 6)
                        }
                    }
                }
                ScrollDelta::Pixels(pt) => {
                    let y = f32::from(pt.y);
                    if y.abs() < 2.0 {
                        0
                    } else {
                        let rounded = (-y / ROW_HEIGHT).round() as isize;
                        if rounded == 0 {
                            if y > 0.0 {
                                -1
                            } else {
                                1
                            }
                        } else {
                            rounded.clamp(-6, 6)
                        }
                    }
                }
            };
            if delta_rows != 0 {
                cx.stop_propagation();
                on_wheel(ClipListAction::ScrollRows(delta_rows), window, cx);
            }
        })
        .child(list_body)
        .child(footer);

    (list_view, rendered_count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_window_bounds_constructed_rows_for_50k_items() {
        // 50,000 条记录在 450px 视口（9 行）+ 上下 4 行预取下，最多只构造 17 行，绝不构造离屏行
        let r_top = visible_window_range(50_000, 0, 450.0, 4);
        assert_eq!(r_top, 0..13);
        let r_mid = visible_window_range(50_000, 12_345, 450.0, 4);
        assert_eq!(r_mid, 12_341..12_358);
        assert_eq!(r_mid.len(), 17);
    }

    #[test]
    fn overscan_top_offset_aligns_anchor_row_to_viewport_top() {
        let r_start = visible_window_range(20, 0, 400.0, 2);
        assert_eq!(r_start, 0..10);
        assert_eq!(overscan_top_offset_px(0, r_start.start), 0.0);

        // scroll_anchor = 1 时 range.start = 0，需上移 1 * ROW_HEIGHT 才能让第 1 行贴顶
        let r_one = visible_window_range(20, 1, 400.0, 2);
        assert_eq!(r_one, 0..11);
        assert_eq!(overscan_top_offset_px(1, r_one.start), -ROW_HEIGHT);

        // 末尾处（20 行，8 行可视，max_anchor = 12），上移 2 行后第 19 行（最后一行）恰好贴底不被裁切
        let r_end = visible_window_range(20, 12, 400.0, 2);
        assert_eq!(r_end, 10..20);
        let offset = overscan_top_offset_px(12, r_end.start);
        assert_eq!(offset, -2.0 * ROW_HEIGHT);
        let last_row_bottom = offset + (r_end.len() as f32) * ROW_HEIGHT;
        assert_eq!(last_row_bottom, 8.0 * ROW_HEIGHT);
    }
}
