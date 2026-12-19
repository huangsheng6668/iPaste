//! GPUI 主面板窗口壳（默认 560×620，side 布局 720×620；严格消费 `MainPanelState` 与 `AppCommands`）。

use gpui::{div, prelude::*, px, Context, Entity, IntoElement, Render, Window};
use ipaste_core::model::{Language, PanelLayout};

use crate::i18n::strings_for;
use crate::main_panel_state::{
    reduce_panel, MainPanelState, PanelCollection, PanelEffect, PanelEvent,
};
use crate::services::AppCommands;
use crate::text_input::TextInputWindow;
use crate::theme::{
    ThemeMode, ThemeTokens, PANEL_DEFAULT_HEIGHT, PANEL_DEFAULT_WIDTH, PANEL_SIDE_WIDTH,
};
use crate::views::main_panel::action_bar::render_action_bar;
use crate::views::main_panel::category_rail::render_category_rail;
use crate::views::main_panel::clip_list::render_clip_list;
use crate::views::main_panel::clip_row::ClipRowModel;
use crate::views::main_panel::inspector::render_inspector;
use crate::views::main_panel::search_bar::render_search_bar;
use crate::views::main_panel::toast::{render_error_banner, render_toast};
use crate::views::main_panel::type_filter::render_type_filter;

pub struct MainPanelWindow {
    pub state: MainPanelState,
    pub search_input: Entity<TextInputWindow>,
    pub layout: PanelLayout,
    pub language: Language,
    pub theme_mode: ThemeMode,
    pub last_rendered_row_count: usize,
    commands: Option<AppCommands>,
}

impl MainPanelWindow {
    pub fn new(commands: Option<AppCommands>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| TextInputWindow::new(window, cx));
        Self {
            state: MainPanelState::default(),
            search_input,
            layout: PanelLayout::Top,
            language: Language::ZhCn,
            theme_mode: ThemeMode::System,
            last_rendered_row_count: 0,
            commands,
        }
    }

    pub fn dispatch(&mut self, event: PanelEvent, cx: &mut Context<Self>) -> Vec<PanelEffect> {
        let effects = reduce_panel(&mut self.state, event);
        cx.notify();
        effects
    }

    pub fn commands(&self) -> Option<&AppCommands> {
        self.commands.as_ref()
    }

    pub fn target_window_size(&self) -> (f32, f32) {
        match self.layout {
            PanelLayout::Top => (PANEL_DEFAULT_WIDTH, PANEL_DEFAULT_HEIGHT),
            PanelLayout::Side => (PANEL_SIDE_WIDTH, PANEL_DEFAULT_HEIGHT),
        }
    }

    fn current_rows(&self) -> Vec<ClipRowModel> {
        match &self.state.collection {
            PanelCollection::History => {
                if !self.state.fallback_groups.is_empty() {
                    self.state
                        .fallback_groups
                        .iter()
                        .flat_map(|g| g.items.iter())
                        .map(|item| ClipRowModel {
                            id: item.id.clone(),
                            clip_type: item.clip_type.clone(),
                            title: item
                                .display_name
                                .clone()
                                .unwrap_or_else(|| item.preview_text.clone()),
                            subtitle: item.preview_text.clone(),
                            timestamp: item.updated_at.clone(),
                            is_pinned: item.is_pinned,
                        })
                        .collect()
                } else {
                    self.state
                        .page
                        .clips
                        .iter()
                        .map(|clip| ClipRowModel {
                            id: clip.id.clone(),
                            clip_type: clip.clip_type.clone(),
                            title: clip
                                .display_name
                                .clone()
                                .unwrap_or_else(|| clip.preview_text.clone()),
                            subtitle: clip.preview_text.clone(),
                            timestamp: clip.last_captured_at.clone(),
                            is_pinned: clip.is_pinned,
                        })
                        .collect()
                }
            }
            PanelCollection::Category { .. } => self
                .state
                .category_items
                .iter()
                .map(|item| ClipRowModel {
                    id: item.id.clone(),
                    clip_type: item.clip_type.clone(),
                    title: item
                        .display_name
                        .clone()
                        .unwrap_or_else(|| item.preview_text.clone()),
                    subtitle: item.preview_text.clone(),
                    timestamp: item.updated_at.clone(),
                    is_pinned: item.is_pinned,
                })
                .collect(),
        }
    }
}

impl Render for MainPanelWindow {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let system_dark = matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        let theme: ThemeTokens = self.theme_mode.resolve(system_dark);
        let strings = strings_for(self.language);
        let rows = self.current_rows();
        let selected_row = self
            .state
            .selected_id
            .as_deref()
            .and_then(|id| rows.iter().find(|r| r.id == id))
            .cloned();

        let viewport_h = f32::from(window.bounds().size.height).max(200.0) - 160.0;
        let (list_el, rendered_count) = render_clip_list(
            &rows,
            self.state.selected_id.as_deref(),
            self.state.scroll_anchor,
            viewport_h,
            !self.state.search_text.is_empty(),
            strings,
            theme,
        );
        self.last_rendered_row_count = rendered_count;

        let show_inspector = self.layout == PanelLayout::Side;

        div()
            .size_full()
            .bg(theme.bg_app)
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(render_search_bar(
                self.search_input.clone(),
                self.state.is_append_copy_enabled,
                self.state.is_listening,
                self.state.loading,
                strings,
                theme,
            ))
            .child(render_category_rail(
                &self.state.categories,
                &self.state.collection,
                strings,
                theme,
            ))
            .when(
                matches!(self.state.collection, PanelCollection::History),
                |el| {
                    el.child(render_type_filter(
                        self.state.type_filter,
                        self.state.page.all_count,
                        self.state.page.text_count,
                        self.state.page.image_count,
                        strings,
                        theme,
                    ))
                },
            )
            .child(render_error_banner(self.state.error.as_deref(), theme))
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .min_h(px(0.))
                    .flex()
                    .flex_row()
                    .overflow_hidden()
                    .child(list_el)
                    .when(show_inspector, |el| {
                        el.child(render_inspector(selected_row.as_ref(), theme))
                    }),
            )
            .child(render_toast(self.state.toast.as_deref(), theme))
            .child(render_action_bar(strings, theme))
    }
}
