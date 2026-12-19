//! 分类标签轨（历史 1 号位 + 可见分类连续编号，无已移除的“动作”页签）。

use gpui::{div, prelude::*, px, IntoElement};
use ipaste_core::model::Category;

use crate::i18n::PrimaryUiStrings;
use crate::main_panel_state::PanelCollection;
use crate::theme::{ThemeTokens, SPINE_WIDTH};

pub fn render_category_rail(
    categories: &[Category],
    active: &PanelCollection,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
) -> impl IntoElement {
    let history_active = matches!(active, PanelCollection::History);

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
        ))
        .children(categories.iter().take(8).map(|cat| {
            let is_active = matches!(active, PanelCollection::Category { id } if id == &cat.id);
            tab_pill(cat.name.clone(), is_active, theme)
        }))
}

fn tab_pill(label: String, active: bool, theme: ThemeTokens) -> impl IntoElement {
    div()
        .px(px(8.))
        .py(px(3.))
        .rounded(px(6.))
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
        .child(label)
}
