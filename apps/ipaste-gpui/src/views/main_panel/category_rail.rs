//! 分类标签轨（Hairline Ledger 圆胶囊导航：历史页签 + 彩色圆点分类，无冗余下划线）。

use gpui::{
    div, prelude::*, px, transparent_black, App, FontWeight, IntoElement, MouseButton, Rgba, Window,
};
use ipaste_core::model::Category;

use super::categories::{button, CategoryAction};
use crate::assets::icon;
use crate::format::{format_count_badge, rgba_from_hex};
use crate::i18n::PrimaryUiStrings;
use crate::main_panel_state::PanelCollection;
use crate::theme::{mono_font_family, ThemeTokens};

pub(crate) struct CategoryRail<'a> {
    pub categories: &'a [Category],
    pub active: &'a PanelCollection,
    pub source: Option<PanelCollection>,
    pub history_count: usize,
    pub scroll: &'a gpui::ScrollHandle,
    pub zh: bool,
}

pub(crate) fn render_category_rail(
    rail: CategoryRail<'_>,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
    on_action: impl Fn(CategoryAction, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let history_active = matches!(rail.active, PanelCollection::History);
    let on_history = on_action.clone();
    let zh = rail.zh;
    let remove = matches!(rail.source, Some(PanelCollection::Category { .. }));
    let selected = rail
        .categories
        .iter()
        .position(|cat| matches!(rail.active, PanelCollection::Category { id } if id == &cat.id));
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
            rail.history_count,
            history_active,
            theme,
            move |window, cx| on_history(CategoryAction::Select(None), window, cx),
        ))
        .child(
            div()
                .id("category-tabs")
                .flex_1()
                .min_w_0()
                .flex()
                .gap(px(5.))
                .overflow_x_scroll()
                .track_scroll(rail.scroll)
                .children(rail.categories.iter().enumerate().map(|(idx, cat)| {
                    let on_tab = on_action.clone();
                    let id = cat.id.clone();
                    category_pill(
                        cat.name.clone(),
                        rgba_from_hex(&cat.color).unwrap_or(theme.accent),
                        selected == Some(idx),
                        theme,
                        move |window, cx| {
                            on_tab(CategoryAction::Select(Some(id.clone())), window, cx)
                        },
                    )
                })),
        )
        .when(rail.source.is_some(), |el| {
            if remove {
                el.child(button(
                    "category-remove",
                    if zh { "移出分类" } else { "Remove" },
                    false,
                    theme,
                    CategoryAction::Remove,
                    on_action.clone(),
                ))
            } else {
                el.child(button(
                    "category-save",
                    if zh { "存入分类" } else { "Save to…" },
                    true,
                    theme,
                    CategoryAction::Save,
                    on_action.clone(),
                ))
            }
        })
        .child(button(
            "category-manage",
            if zh { "管理分类" } else { "Categories" },
            false,
            theme,
            CategoryAction::Manage,
            on_action,
        ))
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
        .when(active, |el| el.debug_selector(|| "category-active".into()))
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
