//! 历史类型筛选条（全部 / 文本 / 图片 + 实时计数徽章）。

use gpui::{div, prelude::*, px, App, IntoElement, MouseButton, Window};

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
    on_select_filter: impl Fn(TypeFilter, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let on_all = on_select_filter.clone();
    let on_text = on_select_filter.clone();
    let on_image = on_select_filter;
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
            move |window, cx| on_all(TypeFilter::All, window, cx),
        ))
        .child(filter_chip(
            format!("{} ({text_count})", strings.filter_text),
            active == TypeFilter::Text,
            theme,
            move |window, cx| on_text(TypeFilter::Text, window, cx),
        ))
        .child(filter_chip(
            format!("{} ({image_count})", strings.filter_image),
            active == TypeFilter::Image,
            theme,
            move |window, cx| on_image(TypeFilter::Image, window, cx),
        ))
}

fn filter_chip(
    label: String,
    active: bool,
    theme: ThemeTokens,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .px(px(8.))
        .py(px(2.))
        .rounded(px(4.))
        .cursor_pointer()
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
        .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
            on_click(window, cx);
        })
        .child(label)
}
