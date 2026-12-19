//! 截图全屏遮罩的选区框绘制层（仅根据冻结帧与物理像素选区渲染，不触碰系统抓屏）。

use gpui::{div, prelude::*, px, IntoElement};
use ipaste_platform::capture::PhysicalRect;

use crate::theme::ThemeTokens;

pub fn render_selection_layer(
    display_id: &str,
    selection: Option<PhysicalRect>,
    theme: ThemeTokens,
) -> impl IntoElement {
    let summary = match selection {
        Some(rect) => format!(
            "{display_id}: {}x{} @ ({},{})",
            rect.width, rect.height, rect.x, rect.y
        ),
        None => format!("{display_id}: Drag to select region (Esc to cancel)"),
    };
    div()
        .size_full()
        .bg(theme.bg_app)
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .px(px(12.))
                .py(px(8.))
                .border_2()
                .border_color(theme.accent)
                .bg(theme.surface)
                .text_size(px(12.))
                .text_color(theme.text_1)
                .child(summary),
        )
}
