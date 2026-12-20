//! 分类标签轨（历史 1 号位 + 可见分类连续编号，无已移除的“动作”页签）。

use gpui::{div, prelude::*, px, App, IntoElement, MouseButton, Window};
use ipaste_core::model::Category;

use crate::i18n::PrimaryUiStrings;
use crate::main_panel_state::PanelCollection;
use crate::theme::{ThemeTokens, SPINE_WIDTH};

pub fn render_category_rail(
    categories: &[Category],
    active: &PanelCollection,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
    on_select_tab: impl Fn(usize, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let history_active = matches!(active, PanelCollection::History);
    let on_history = on_select_tab.clone();

    div()
        .w_full()
        .px(px(12.))
        .py(px(6.))
        .border_b_1()
        .border_color(theme.border_hairline)
        .bg(theme.surface)
        .flex()
        .items_center()
        .gap(px(6.))
        .overflow_hidden()
        .child(tab_pill(
            strings.tab_history.to_string(),
            history_active,
            theme,
            move |window, cx| on_history(0, window, cx),
        ))
        .children(categories.iter().take(8).enumerate().map(|(idx, cat)| {
            let is_active = matches!(active, PanelCollection::Category { id } if id == &cat.id);
            let on_tab = on_select_tab.clone();
            let tab_index = idx + 1;
            tab_pill(cat.name.clone(), is_active, theme, move |window, cx| {
                on_tab(tab_index, window, cx);
            })
        }))
}

fn tab_pill(
    label: String,
    active: bool,
    theme: ThemeTokens,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .px(px(8.))
        .py(px(3.))
        .rounded(px(6.))
        .cursor_pointer()
        .border_b(px(if active { SPINE_WIDTH } else { 0.0 }))
        .border_color(theme.accent)
        .bg(if active {
            theme.accent_soft
        } else {
            theme.surface_inset
        })
        .text_size(px(12.))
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
