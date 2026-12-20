//! 原生 GPUI 更新对话框窗口壳。

use gpui::{div, prelude::*, Context, IntoElement, Render, Window};

use crate::theme::ThemeMode;
use crate::updater::{
    reduce_update_dialog, UpdateDialogEffect, UpdateDialogEvent, UpdateDialogState,
};
use crate::views::update_dialog::render_update_dialog;

pub struct UpdateDialogWindow {
    pub state: UpdateDialogState,
    pub theme_mode: ThemeMode,
}

impl UpdateDialogWindow {
    pub fn new(_window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self {
            state: UpdateDialogState {
                visible: true,
                ..UpdateDialogState::default()
            },
            theme_mode: ThemeMode::System,
        }
    }

    pub fn dispatch(
        &mut self,
        event: UpdateDialogEvent,
        cx: &mut Context<Self>,
    ) -> Vec<UpdateDialogEffect> {
        let effects = reduce_update_dialog(&mut self.state, event);
        cx.notify();
        effects
    }
}

impl Render for UpdateDialogWindow {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let system_dark = matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        let theme = self.theme_mode.resolve(system_dark);
        div()
            .size_full()
            .child(render_update_dialog(&self.state, theme))
    }
}
