//! 查看器图片舞台（显示缩放百分比与旋转角度元数据；OCR 槽位由 Phase 3 专项计划提供）。

use gpui::{div, prelude::*, px, FontWeight, IntoElement};

use crate::assets::icon;
use crate::theme::{mono_font_family, ThemeTokens, CARD_RADIUS};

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
        .bg(theme.bg_app)
        .flex()
        .flex_col()
        .child(
            div()
                .flex_1()
                .w_full()
                .rounded(px(CARD_RADIUS))
                .border_1()
                .border_color(theme.border_hairline)
                .bg(theme.surface_code)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(10.))
                .child(
                    div()
                        .size(px(48.))
                        .rounded(px(CARD_RADIUS))
                        .bg(theme.surface)
                        .border_1()
                        .border_color(theme.border_hairline)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("image", 22.0, theme.accent_strong)),
                )
                .child(
                    div()
                        .px(px(10.))
                        .py(px(3.))
                        .rounded_full()
                        .border_1()
                        .border_color(theme.border_hairline)
                        .bg(theme.surface)
                        .font_family(mono_font_family())
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_1)
                        .child(format!("{zoom_percent}% · {rotation_degrees}°")),
                )
                .child(
                    div()
                        .max_w(px(520.))
                        .truncate()
                        .font_family(mono_font_family())
                        .text_size(px(11.))
                        .text_color(theme.text_3)
                        .child(image_path.to_string()),
                ),
        )
}
