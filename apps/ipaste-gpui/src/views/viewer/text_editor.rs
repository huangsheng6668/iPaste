//! 查看器纯文本草稿区（所有文本/HTML/代码一律作为惰性纯文本展示，不执行、不渲染 HTML）。

use gpui::{div, prelude::*, px, IntoElement};

use crate::theme::ThemeTokens;

pub fn render_text_editor(draft_text: &str, theme: ThemeTokens) -> impl IntoElement {
    div()
        .flex_1()
        .w_full()
        .p(px(14.))
        .bg(theme.surface_inset)
        .text_size(px(13.))
        .text_color(theme.text_1)
        .overflow_hidden()
        .child(draft_text.to_string())
}
