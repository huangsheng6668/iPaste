//! 单条平铺账本行（Hairline Ledger：50px 定高 + 左侧 2px 青绿脊线，无嵌套卡片、无 HTML 渲染）。

use gpui::{div, prelude::*, px, Div};

use crate::theme::{ThemeTokens, ROW_HEIGHT, SPINE_WIDTH};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipRowModel {
    pub id: String,
    pub clip_type: String,
    pub title: String,
    pub subtitle: String,
    pub timestamp: String,
    pub is_pinned: bool,
}

pub fn render_clip_row(row: &ClipRowModel, selected: bool, theme: ThemeTokens) -> Div {
    div()
        .w_full()
        .h(px(ROW_HEIGHT))
        .cursor_pointer()
        .border_b_1()
        .border_color(theme.border_hairline)
        .border_l(px(if selected { SPINE_WIDTH } else { 0.0 }))
        .bg(if selected {
            theme.row_selected
        } else {
            theme.surface
        })
        .px(px(10.))
        .flex()
        .flex_col()
        .justify_center()
        .gap(px(2.))
        .overflow_hidden()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(theme.text_1)
                        .overflow_hidden()
                        .child(row.title.clone()),
                )
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(theme.text_3)
                        .child(row.clip_type.clone()),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.text_2)
                        .overflow_hidden()
                        .child(row.subtitle.clone()),
                )
                .child(
                    div()
                        .text_size(px(10.))
                        .text_color(theme.text_faint)
                        .child(row.timestamp.clone()),
                ),
        )
}
