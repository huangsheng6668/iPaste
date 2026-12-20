//! 虚拟化剪贴板列表：仅渲染可视窗口 ± 有界 overscan 行，支持滚轮滚动与双击快速粘贴。

use std::ops::Range;

use gpui::{
    div, prelude::*, px, App, FontWeight, IntoElement, MouseButton, ScrollDelta, ScrollWheelEvent,
    Window,
};

use crate::assets::icon;
use crate::i18n::PrimaryUiStrings;
use crate::theme::{ThemeTokens, CARD_RADIUS, ROW_HEIGHT};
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

#[derive(Debug, Clone, Copy)]
pub struct ClipListViewport {
    pub scroll_anchor: usize,
    pub height_px: f32,
    pub has_search: bool,
    pub zh: bool,
}

#[derive(Debug, Clone)]
pub enum ClipListAction {
    Select(String),
    Activate(String),
    ScrollRows(isize),
}

pub fn render_clip_list(
    rows: &[ClipRowModel],
    selected_id: Option<&str>,
    viewport: ClipListViewport,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
    on_action: impl Fn(ClipListAction, &mut Window, &mut App) + Clone + 'static,
) -> (impl IntoElement, usize) {
    let has_search = viewport.has_search;
    let zh = viewport.zh;
    if rows.is_empty() {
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

    let range = visible_window_range(rows.len(), viewport.scroll_anchor, viewport.height_px, 4);
    let rendered_count = range.len();
    let on_wheel = on_action.clone();

    let list_view = div()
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
                    if pt.y > 0.0 {
                        -2
                    } else if pt.y < 0.0 {
                        2
                    } else {
                        0
                    }
                }
                ScrollDelta::Pixels(pt) => {
                    let y = f32::from(pt.y);
                    if y > 4.0 {
                        -1
                    } else if y < -4.0 {
                        1
                    } else {
                        0
                    }
                }
            };
            if delta_rows != 0 {
                on_wheel(ClipListAction::ScrollRows(delta_rows), window, cx);
            }
        })
        .children(rows[range].iter().map(|row| {
            let is_selected = selected_id == Some(row.id.as_str());
            let row_id = row.id.clone();
            let paste_id = row.id.clone();
            let on_click = on_action.clone();
            let on_paste = on_action.clone();
            render_clip_row(row, is_selected, zh, theme, move |window, cx| {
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
}
