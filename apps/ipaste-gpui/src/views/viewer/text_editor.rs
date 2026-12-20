//! 查看器纯文本草稿区（所有文本/HTML/代码一律作为惰性纯文本展示，不执行、不渲染 HTML）。

use gpui::{div, prelude::*, px, FontWeight, IntoElement};

use crate::assets::icon;
use crate::format::is_code_snippet;
use crate::theme::{mono_font_family, ThemeTokens, CARD_RADIUS};

pub fn render_text_editor(draft_text: &str, theme: ThemeTokens) -> impl IntoElement {
    let lines = draft_text.lines().count().max(1);
    let chars = draft_text.chars().count();
    let bytes = draft_text.len();
    let code_like = is_code_snippet("text", draft_text);

    let mut content = div()
        .flex_1()
        .w_full()
        .min_h(px(0.))
        .p(px(16.))
        .text_size(px(if code_like { 12.5 } else { 13.5 }))
        .line_height(px(21.))
        .text_color(theme.text_1)
        .overflow_hidden();

    if code_like {
        content = content.font_family(mono_font_family());
    }

    div()
        .flex_1()
        .w_full()
        .min_h(px(0.))
        .p(px(14.))
        .bg(theme.bg_app)
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(
            div()
                .flex_1()
                .w_full()
                .min_h(px(0.))
                .rounded(px(CARD_RADIUS))
                .border_1()
                .border_color(theme.border_hairline)
                .bg(theme.surface)
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(
                    div()
                        .w_full()
                        .h(px(30.))
                        .px(px(12.))
                        .border_b_1()
                        .border_color(theme.border_hairline)
                        .bg(theme.surface_code)
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(icon(
                                    if code_like { "code" } else { "type" },
                                    12.5,
                                    theme.text_3,
                                ))
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.text_2)
                                        .child(if code_like {
                                            "Code / Text"
                                        } else {
                                            "Plain Text"
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .font_family(mono_font_family())
                                .text_size(px(10.5))
                                .text_color(theme.text_3)
                                .child("UTF-8 · Inert"),
                        ),
                )
                .child(content.child(if draft_text.is_empty() {
                    "(Empty clip)".to_string()
                } else {
                    draft_text.to_string()
                }))
                .child(
                    div()
                        .w_full()
                        .h(px(28.))
                        .px(px(12.))
                        .border_t_1()
                        .border_color(theme.border_hairline)
                        .bg(theme.surface_code)
                        .flex()
                        .items_center()
                        .justify_between()
                        .font_family(mono_font_family())
                        .text_size(px(10.5))
                        .text_color(theme.text_3)
                        .child(format!("{lines} lines · {chars} chars"))
                        .child(format!("{bytes} bytes")),
                ),
        )
}
