//! 分类标签轨（Hairline Ledger 圆胶囊导航：历史页签 + 彩色圆点分类，无冗余下划线）。

use gpui::{
    div, prelude::*, px, transparent_black, App, FontWeight, IntoElement, MouseButton, Rgba, Window,
};
use ipaste_core::model::Category;

use crate::assets::icon;
use crate::format::{format_count_badge, rgba_from_hex};
use crate::i18n::PrimaryUiStrings;
use crate::main_panel_state::PanelCollection;
use crate::theme::{mono_font_family, ThemeTokens};

pub fn render_category_rail(
    categories: &[Category],
    active: &PanelCollection,
    history_count: usize,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
    on_select_tab: impl Fn(usize, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let history_active = matches!(active, PanelCollection::History);
    let on_history = on_select_tab.clone();

    div()
        .w_full()
        .px(px(12.))
        .pb(px(8.))
        .flex()
        .items_center()
        .gap(px(5.))
        .overflow_hidden()
        .child(history_pill(
            strings.tab_history,
            history_count,
            history_active,
            theme,
            move |window, cx| on_history(0, window, cx),
        ))
        .children(categories.iter().take(8).enumerate().map(|(idx, cat)| {
            let is_active = matches!(active, PanelCollection::Category { id } if id == &cat.id);
            let on_tab = on_select_tab.clone();
            let tab_index = idx + 1;
            let dot_color = rgba_from_hex(&cat.color).unwrap_or(theme.accent);
            category_pill(
                cat.name.clone(),
                dot_color,
                is_active,
                theme,
                move |window, cx| {
                    on_tab(tab_index, window, cx);
                },
            )
        }))
}

fn history_pill(
    label: &'static str,
    count: usize,
    active: bool,
    theme: ThemeTokens,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let fg = if active {
        theme.accent_strong
    } else {
        theme.text_2
    };
    let mut el = div()
        .h(px(26.))
        .px(px(9.))
        .rounded_full()
        .cursor_pointer()
        .border_1()
        .flex()
        .items_center()
        .gap(px(5.))
        .flex_shrink_0()
        .text_size(px(12.))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(fg);

    if active {
        el = el.bg(theme.accent_soft).border_color(theme.border_accent);
    } else {
        el = el
            .border_color(transparent_black())
            .hover(|s| s.bg(theme.surface_hover).text_color(theme.text_1));
    }

    el.on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
        cx.stop_propagation();
        on_click(window, cx);
    })
    .child(icon("clock", 12.0, fg))
    .child(label)
    .when(count > 0, |pill| {
        pill.child(
            div()
                .px(px(5.))
                .py(px(1.))
                .rounded_full()
                .bg(if active {
                    theme.surface
                } else {
                    theme.surface_inset
                })
                .font_family(mono_font_family())
                .text_size(px(10.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if active {
                    theme.accent_strong
                } else {
                    theme.text_3
                })
                .child(format_count_badge(count)),
        )
    })
}

fn category_pill(
    label: String,
    dot_color: Rgba,
    active: bool,
    theme: ThemeTokens,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let mut el = div()
        .h(px(26.))
        .px(px(9.))
        .rounded_full()
        .cursor_pointer()
        .border_1()
        .flex()
        .items_center()
        .gap(px(6.))
        .flex_shrink_0()
        .text_size(px(12.))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(if active {
            theme.accent_strong
        } else {
            theme.text_2
        });

    if active {
        el = el.bg(theme.accent_soft).border_color(theme.border_accent);
    } else {
        el = el
            .border_color(transparent_black())
            .hover(|s| s.bg(theme.surface_hover).text_color(theme.text_1));
    }

    el.on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
        cx.stop_propagation();
        on_click(window, cx);
    })
    .child(
        div()
            .size(px(7.))
            .rounded_full()
            .bg(dot_color)
            .flex_shrink_0(),
    )
    .child(div().max_w(px(110.)).truncate().child(label))
}
