//! 历史类型分段筛选条（Segmented Control：凹槽轨道 + 抬升选中段 + 等宽计数 + 快捷键提示）。

use gpui::{
    div, prelude::*, px, transparent_black, App, FontWeight, IntoElement, MouseButton, Window,
};

use crate::assets::icon;
use crate::format::{format_count_badge, primary_mod_label};
use crate::i18n::PrimaryUiStrings;
use crate::search::TypeFilter;
use crate::theme::{mono_font_family, ThemeTokens, CONTROL_RADIUS};

pub struct TypeFilterCounts {
    pub all: usize,
    pub text: usize,
    pub image: usize,
}

pub fn render_type_filter(
    active: TypeFilter,
    counts: TypeFilterCounts,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
    on_select_filter: impl Fn(TypeFilter, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let on_all = on_select_filter.clone();
    let on_text = on_select_filter.clone();
    let on_image = on_select_filter;
    let cycle_hint = format!("{}+G", primary_mod_label());

    div()
        .w_full()
        .px(px(12.))
        .pb(px(8.))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(
            div()
                .p(px(2.))
                .rounded(px(CONTROL_RADIUS))
                .bg(theme.surface_inset)
                .border_1()
                .border_color(theme.border_hairline)
                .flex()
                .items_center()
                .gap(px(2.))
                .child(segment_item(
                    "layers",
                    strings.filter_all,
                    counts.all,
                    active == TypeFilter::All,
                    theme,
                    move |window, cx| on_all(TypeFilter::All, window, cx),
                ))
                .child(segment_item(
                    "type",
                    strings.filter_text,
                    counts.text,
                    active == TypeFilter::Text,
                    theme,
                    move |window, cx| on_text(TypeFilter::Text, window, cx),
                ))
                .child(segment_item(
                    "image",
                    strings.filter_image,
                    counts.image,
                    active == TypeFilter::Image,
                    theme,
                    move |window, cx| on_image(TypeFilter::Image, window, cx),
                )),
        )
        .child(
            div()
                .px(px(5.))
                .py(px(1.))
                .rounded(px(4.))
                .border_1()
                .border_color(theme.border_hairline)
                .bg(theme.surface_inset)
                .font_family(mono_font_family())
                .text_size(px(10.))
                .text_color(theme.text_faint)
                .flex_shrink_0()
                .child(cycle_hint),
        )
}

fn segment_item(
    icon_name: &'static str,
    label: &'static str,
    count: usize,
    active: bool,
    theme: ThemeTokens,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let fg = if active { theme.text_1 } else { theme.text_2 };
    let icon_fg = if active {
        theme.accent_strong
    } else {
        theme.text_3
    };

    let mut el = div()
        .h(px(22.))
        .px(px(8.))
        .rounded(px(4.))
        .cursor_pointer()
        .border_1()
        .flex()
        .items_center()
        .gap(px(4.))
        .text_size(px(11.5))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(fg);

    if active {
        el = el
            .bg(theme.surface)
            .border_color(theme.border_hairline)
            .shadow(theme.shadow_xs());
    } else {
        el = el
            .border_color(transparent_black())
            .hover(|s| s.text_color(theme.text_1));
    }

    el.on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
        cx.stop_propagation();
        on_click(window, cx);
    })
    .child(icon(icon_name, 11.5, icon_fg))
    .child(label)
    .child(
        div()
            .font_family(mono_font_family())
            .text_size(px(10.))
            .text_color(if active { theme.text_2 } else { theme.text_3 })
            .child(format_count_badge(count)),
    )
}
