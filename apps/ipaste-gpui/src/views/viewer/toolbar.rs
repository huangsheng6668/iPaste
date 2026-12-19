//! 查看器顶部工具栏（标题、置顶、保存/复制状态、关闭确认状态）。

use gpui::{div, prelude::*, px, IntoElement};

use crate::i18n::PrimaryUiStrings;
use crate::theme::ThemeTokens;
use crate::viewer_state::ViewerState;

pub fn render_viewer_toolbar(
    state: &ViewerState,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
) -> impl IntoElement {
    let title = state
        .loaded_item
        .as_ref()
        .and_then(|i| i.display_name.clone())
        .unwrap_or_else(|| strings.viewer_title.to_string());

    div()
        .w_full()
        .h(px(44.))
        .px(px(12.))
        .border_b_1()
        .border_color(theme.border_hairline)
        .bg(theme.surface)
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(14.))
                        .text_color(theme.text_1)
                        .child(title),
                )
                .when(state.is_dirty, |el| {
                    el.child(
                        div()
                            .px(px(6.))
                            .py(px(1.))
                            .rounded(px(4.))
                            .bg(theme.accent_soft)
                            .text_size(px(11.))
                            .text_color(theme.accent_strong)
                            .child("*"),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(toolbar_btn(strings.viewer_copy, false, theme))
                .child(toolbar_btn(strings.viewer_save, state.is_dirty, theme)),
        )
}

fn toolbar_btn(label: &'static str, primary: bool, theme: ThemeTokens) -> impl IntoElement {
    div()
        .px(px(10.))
        .py(px(4.))
        .rounded(px(6.))
        .bg(if primary {
            theme.accent_fill
        } else {
            theme.surface_inset
        })
        .text_size(px(12.))
        .text_color(if primary {
            theme.on_accent_fill
        } else {
            theme.text_1
        })
        .child(label)
}
