//! 虚拟化剪贴板列表：仅渲染可视窗口 ± 有界 overscan 行，不在绘制期查询 SQLite 或解码图片。

use std::ops::Range;

use gpui::{div, prelude::*, px, App, IntoElement, MouseButton, Window};

use crate::i18n::PrimaryUiStrings;
use crate::theme::{ThemeTokens, ROW_HEIGHT};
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
}

pub fn render_clip_list(
    rows: &[ClipRowModel],
    selected_id: Option<&str>,
    viewport: ClipListViewport,
    has_search: bool,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
    on_select_row: impl Fn(String, &mut Window, &mut App) + Clone + 'static,
) -> (impl IntoElement, usize) {
    if rows.is_empty() {
        let empty_text = if has_search {
            strings.empty_search
        } else {
            strings.empty_history
        };
        let empty_view = div()
            .flex_1()
            .w_full()
            .bg(theme.surface)
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(13.))
            .text_color(theme.text_3)
            .child(empty_text);
        return (empty_view, 0);
    }

    let range = visible_window_range(rows.len(), viewport.scroll_anchor, viewport.height_px, 4);
    let rendered_count = range.len();

    let list_view = div()
        .flex_1()
        .w_full()
        .bg(theme.surface)
        .flex()
        .flex_col()
        .overflow_hidden()
        .children(rows[range].iter().map(|row| {
            let is_selected = selected_id == Some(row.id.as_str());
            let row_id = row.id.clone();
            let on_click = on_select_row.clone();
            render_clip_row(row, is_selected, theme).on_mouse_down(
                MouseButton::Left,
                move |_ev, window, cx| {
                    on_click(row_id.clone(), window, cx);
                },
            )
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
