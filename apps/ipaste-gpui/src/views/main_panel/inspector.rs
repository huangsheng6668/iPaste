//! 右侧/侧栏检查器（仅在 side 模式或宽窗展示当前选中条目的惰性纯文本摘要与元数据）。

use gpui::{div, prelude::*, px, IntoElement};

use crate::theme::ThemeTokens;
use crate::views::main_panel::clip_row::ClipRowModel;

pub fn render_inspector(selected: Option<&ClipRowModel>, theme: ThemeTokens) -> impl IntoElement {
    div()
        .w(px(264.))
        .h_full()
        .border_l_1()
        .border_color(theme.border_hairline)
        .bg(theme.surface)
        .p(px(12.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .overflow_hidden()
        .when_some(selected, |el, item| {
            el.child(
                div()
                    .text_size(px(13.))
                    .text_color(theme.text_1)
                    .child(item.title.clone()),
            )
            .child(
                div()
                    .p(px(8.))
                    .rounded(px(6.))
                    .bg(theme.surface_inset)
                    .text_size(px(12.))
                    .text_color(theme.text_2)
                    .child(item.subtitle.clone()),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.text_3)
                    .child(format!("{} · {}", item.clip_type, item.timestamp)),
            )
        })
}
