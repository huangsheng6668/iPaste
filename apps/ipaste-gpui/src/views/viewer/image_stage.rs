//! 查看器图片舞台（显示缩放百分比与旋转角度元数据；OCR 槽位由 Phase 3 专项计划提供）。

use gpui::{div, prelude::*, px, IntoElement};

use crate::theme::ThemeTokens;

pub fn render_image_stage(
    image_path: &str,
    zoom_percent: u16,
    rotation_degrees: u16,
    theme: ThemeTokens,
) -> impl IntoElement {
    div()
        .flex_1()
        .w_full()
        .p(px(14.))
        .bg(theme.surface_inset)
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .child(
            div()
                .text_size(px(13.))
                .text_color(theme.text_1)
                .child(format!(
                    "Image Stage · {zoom_percent}% · {rotation_degrees}°"
                )),
        )
        .child(
            div()
                .text_size(px(11.))
                .text_color(theme.text_3)
                .child(image_path.to_string()),
        )
}
