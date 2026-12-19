//! 历史类型筛选条（全部 / 文本 / 图片 + 实时计数徽章）。

use gpui::{div, prelude::*, px, IntoElement};

use crate::i18n::PrimaryUiStrings;
use crate::search::TypeFilter;
use crate::theme::ThemeTokens;

pub fn render_type_filter(
    active: TypeFilter,
    all_count: usize,
    text_count: usize,
    image_count: usize,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
) -> impl IntoElement {
    div()
        .w_full()
        .px(px(12.))
        .py(px(5.))
        .border_b_1()
        .border_color(theme.border_hairline)
        .bg(theme.surface)
        .flex()
        .items_center()
        .gap(px(6.))
        .child(filter_chip(
            format!("{} ({all_count})", strings.filter_all),
            active == TypeFilter::All,
            theme,
        ))
        .child(filter_chip(
            format!("{} ({text_count})", strings.filter_text),
            active == TypeFilter::Text,
            theme,
        ))
        .child(filter_chip(
            format!("{} ({image_count})", strings.filter_image),
            active == TypeFilter::Image,
            theme,
        ))
}

fn filter_chip(label: String, active: bool, theme: ThemeTokens) -> impl IntoElement {
    div()
        .px(px(8.))
        .py(px(2.))
        .rounded(px(4.))
        .bg(if active {
            theme.accent_soft
        } else {
            theme.surface_inset
        })
        .text_size(px(11.))
        .text_color(if active {
            theme.accent_strong
        } else {
            theme.text_2
        })
        .child(label)
}
