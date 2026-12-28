use gpui::{
    prelude::*, Context, Entity, Focusable, KeyDownEvent, ScrollHandle, Subscription, Window,
};
use ipaste_core::model::{Category, Language};
use ipaste_core::store::categories::{CategoryChange, ClipVersion};

use super::MainPanelWindow;
use crate::keyboard::PanelCommand;
use crate::main_panel_state::{PanelCollection, PanelEvent};
use crate::text_input::{TextInputEvent, TextInputWindow};
use crate::views::main_panel::categories::{
    CategoryAction as Action, CategoryPage, Editor, COLORS,
};

pub(super) struct CategoryUi {
    pub page: Option<CategoryPage>,
    pub input: Entity<TextInputWindow>,
    pub rail: ScrollHandle,
    pub epoch: u64,
    pub busy: bool,
}

impl CategoryUi {
    pub fn new(window: &mut Window, cx: &mut Context<MainPanelWindow>) -> (Self, Subscription) {
        let input = cx.new(|cx| TextInputWindow::new_embedded(window, cx));
        let subscription = cx.subscribe_in(&input, window, |panel, input, event, window, cx| {
            if !input.read(cx).accepts_input(window) || input.read(cx).is_composing() {
                return;
            }
            if panel
                .category_ui
                .page
                .as_ref()
                .is_none_or(|p| p.editor.is_none())
            {
                return;
            }
            match event {
                TextInputEvent::Submitted(_) => panel.category_action(Action::Submit, window, cx),
                TextInputEvent::EscapePressed => panel.category_action(Action::Cancel, window, cx),
                _ => {}
            }
        });
        (
            Self {
                input,
                page: None,
                rail: ScrollHandle::default(),
                busy: false,
                epoch: 0,
            },
            subscription,
        )
    }
}

impl MainPanelWindow {
    pub(super) fn is_zh(&self) -> bool {
        matches!(self.language, Language::System | Language::ZhCn)
    }

    pub(super) fn sync_category_scroll(&self) {
        if let PanelCollection::Category { id } = &self.state.collection {
            if let Some(index) = self.state.category_order.iter().position(|v| v == id) {
                self.category_ui.rail.scroll_to_item(index);
            }
        }
        if let Some(page) = &self.category_ui.page {
            if let Some(index) = self
                .state
                .category_order
                .iter()
                .position(|v| Some(v) == page.cursor.as_ref())
            {
                page.scroll.scroll_to_item(index);
            }
        }
    }

    pub(super) fn apply_categories(
        &mut self,
        categories: Vec<Category>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.state.collection.clone();
        self.dispatch(PanelEvent::CategoriesLoaded { categories }, cx);
        if self.state.collection != before {
            self.dispatch_and_run(PanelEvent::Refresh, window, cx);
        }
    }

    pub(super) fn reload_categories(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(commands) = &self.commands else {
            return;
        };
        self.category_ui.epoch += 1;
        let epoch = self.category_ui.epoch;
        let task = commands.list_categories();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |panel, window, cx| {
                if epoch != panel.category_ui.epoch {
                    return;
                }
                match result {
                    Ok(categories) => panel.apply_categories(categories, window, cx),
                    Err(err) => panel.category_error(err.to_string(), cx),
                }
            });
        })
        .detach();
    }

    fn category_error(&mut self, error: String, cx: &mut Context<Self>) {
        if let Some(page) = &mut self.category_ui.page {
            page.error = Some(error);
            cx.notify();
        } else {
            self.dispatch(PanelEvent::ActionToast(error), cx);
        }
    }

    fn close_categories(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.category_ui.page = None;
        window.focus(&self.panel_focus_handle);
        self.sync_category_scroll();
        cx.notify();
    }

    pub(super) fn write_category(
        &mut self,
        change: CategoryChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(commands) = &self.commands else {
            return;
        };
        if self.category_ui.busy {
            return;
        }
        let saving = matches!(
            &change,
            CategoryChange::Create {
                source: Some(_),
                ..
            } | CategoryChange::Save { .. }
        );
        let creating = matches!(&change, CategoryChange::Create { .. });
        self.category_ui.busy = true;
        self.category_ui.epoch += 1;
        let epoch = self.category_ui.epoch;
        let job = commands.change_category(change);
        window.focus(&self.panel_focus_handle);
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |panel, window, cx| {
                panel.category_ui.busy = false;
                match result {
                    Ok(categories) => {
                        if let Some(page) = &mut panel.category_ui.page {
                            page.error = None;
                            page.editor = None;
                            if creating {
                                page.cursor = categories.last().map(|cat| cat.id.clone());
                            }
                        }
                        if epoch == panel.category_ui.epoch {
                            panel.apply_categories(categories, window, cx);
                        }
                        if saving {
                            panel.close_categories(window, cx);
                            let message = if panel.is_zh() {
                                "已保存到分类"
                            } else {
                                "Saved to category"
                            };
                            panel.dispatch(PanelEvent::ActionToast(message.into()), cx);
                        }
                        panel.sync_category_scroll();
                    }
                    Err(error) => {
                        panel.category_error(error.to_string(), cx);
                        if panel
                            .category_ui
                            .page
                            .as_ref()
                            .is_some_and(|p| p.editor.is_some())
                        {
                            window.focus(&panel.category_ui.input.read(cx).focus_handle(cx));
                        }
                        panel.reload_categories(window, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn begin_category_edit(
        &mut self,
        original: Option<Category>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = self
            .category_ui
            .page
            .get_or_insert_with(CategoryPage::default);
        let color = original
            .as_ref()
            .map(|cat| cat.color.clone())
            .unwrap_or_else(|| COLORS[self.state.categories.len() % COLORS.len()].into());
        let name = original.as_ref().map_or("", |cat| cat.name.as_str());
        self.category_ui.input.update(cx, |input, cx| {
            input.set_text(name, cx);
            window.focus(&input.focus_handle(cx));
        });
        if let Some(cat) = &original {
            page.cursor = Some(cat.id.clone());
        }
        page.editor = Some(Editor { original, color });
        page.error = None;
        cx.notify();
    }

    pub(super) fn category_action(
        &mut self,
        action: Action,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.commands.is_none()
            || self.category_ui.busy
            || self.search_input.read(cx).is_composing()
        {
            return;
        }
        let page = &mut self.category_ui.page;
        match action {
            Action::Save | Action::Manage => {
                let source = if matches!(action, Action::Save) {
                    if self.state.selected_source() != Some(PanelCollection::History) {
                        return;
                    }
                    let Some(index) = self.state.selected_index() else {
                        return;
                    };
                    let clip = &self.state.page.clips[index];
                    Some(ClipVersion {
                        id: clip.id.clone(),
                        content_hash: clip.content_hash.clone(),
                    })
                } else {
                    None
                };
                let cursor = match &self.state.collection {
                    PanelCollection::Category { id } => Some(id.clone()),
                    PanelCollection::History => self.state.category_order.first().cloned(),
                };
                *page = Some(CategoryPage {
                    source,
                    cursor,
                    ..Default::default()
                });
                window.focus(&self.panel_focus_handle);
                self.sync_category_scroll();
                cx.notify();
            }
            Action::Remove => {
                if matches!(
                    self.state.selected_source(),
                    Some(PanelCollection::Category { .. })
                ) {
                    self.dispatch_and_run(PanelEvent::Command(PanelCommand::Delete), window, cx);
                }
            }
            Action::Select(id) => {
                let index = match &id {
                    Some(id) => {
                        let Some(index) = self.state.category_order.iter().position(|c| c == id)
                        else {
                            return;
                        };
                        if let Some(source) = page.as_ref().and_then(|p| p.source.clone()) {
                            self.write_category(
                                CategoryChange::Save {
                                    source,
                                    category_id: id.clone(),
                                },
                                window,
                                cx,
                            );
                            return;
                        }
                        index + 1
                    }
                    None => 0,
                };
                self.close_categories(window, cx);
                self.dispatch_and_run(
                    PanelEvent::Command(PanelCommand::SelectCategoryIndex { index }),
                    window,
                    cx,
                );
            }
            Action::New => self.begin_category_edit(None, window, cx),
            Action::Edit(id) => {
                if let Some(cat) = self.state.categories.iter().find(|c| c.id == id) {
                    self.begin_category_edit(Some(cat.clone()), window, cx);
                }
            }
            Action::Move(id, delta) => {
                let Some(index) = self.state.category_order.iter().position(|c| c == &id) else {
                    return;
                };
                let next = index.saturating_add_signed(delta as isize);
                if next == index || next >= self.state.category_order.len() {
                    return;
                }
                if let Some(page) = page {
                    page.cursor = Some(id.clone());
                }
                self.dispatch(PanelEvent::BeginCategoryDrag { id }, cx);
                self.dispatch(PanelEvent::MoveCategoryDrag { to_index: next }, cx);
                self.dispatch_and_run(PanelEvent::CommitCategoryDrag, window, cx);
            }
            Action::Color(color) => {
                if let Some(editor) = page.as_mut().and_then(|p| p.editor.as_mut()) {
                    editor.color = color.to_string();
                    window.focus(&self.category_ui.input.read(cx).focus_handle(cx));
                    cx.notify();
                }
            }
            Action::Submit => {
                let Some(page) = page else { return };
                let Some(editor) = &page.editor else { return };
                let input = self.category_ui.input.read(cx);
                if input.is_composing() {
                    return;
                }
                let name = input.text().to_string();
                let color = editor.color.clone();
                let change = match &editor.original {
                    Some(original) => CategoryChange::Edit {
                        original: original.clone(),
                        name,
                        color,
                    },
                    None => CategoryChange::Create {
                        name,
                        color,
                        source: page.source.clone(),
                    },
                };
                self.write_category(change, window, cx);
            }
            Action::Cancel => {
                if let Some(page) = page.as_mut().filter(|p| p.editor.is_some()) {
                    page.editor = None;
                    page.error = None;
                    window.focus(&self.panel_focus_handle);
                    self.sync_category_scroll();
                    cx.notify();
                } else {
                    self.close_categories(window, cx);
                }
            }
        }
    }

    pub(super) fn category_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(page) = &mut self.category_ui.page else {
            return;
        };
        if self.category_ui.busy {
            cx.stop_propagation();
            return;
        }
        let key = event.keystroke.key.as_str();
        let mods = &event.keystroke.modifiers;
        let primary = mods.platform || mods.control;
        if let Some(editor) = &page.editor {
            let input = self.category_ui.input.read(cx);
            if input.is_composing() {
                return;
            }
            // When focus is in the field, the input action handles Enter and Escape.
            if !input.focus_handle(cx).is_focused(window) {
                let action = match key {
                    "escape" | "esc" => Some(Action::Cancel),
                    "enter" | "return" => Some(Action::Submit),
                    _ => None,
                };
                if let Some(action) = action {
                    self.category_action(action, window, cx);
                    cx.stop_propagation();
                    return;
                }
            }
            if key == "tab" {
                let current = COLORS
                    .iter()
                    .position(|c| editor.color.eq_ignore_ascii_case(c))
                    .unwrap_or(0);
                let next = (current + if mods.shift { COLORS.len() - 1 } else { 1 }) % COLORS.len();
                self.category_action(Action::Color(COLORS[next]), window, cx);
                cx.stop_propagation();
            }
            return;
        }
        let action = match key {
            "escape" | "esc" => Some(Action::Cancel),
            "n" if primary => Some(Action::New),
            "e" if !primary && page.source.is_none() => page.cursor.clone().map(Action::Edit),
            "enter" | "return" => page.cursor.clone().map(|id| Action::Select(Some(id))),
            "up" | "down" if !self.state.category_order.is_empty() => {
                let delta = if key == "up" { -1 } else { 1 };
                if primary && page.source.is_none() {
                    page.cursor.clone().map(|id| Action::Move(id, delta))
                } else {
                    let order = &self.state.category_order;
                    let index = order
                        .iter()
                        .position(|id| Some(id) == page.cursor.as_ref())
                        .map_or(0, |i| {
                            i.saturating_add_signed(delta as isize).min(order.len() - 1)
                        });
                    page.cursor = Some(order[index].clone());
                    page.scroll.scroll_to_item(index);
                    cx.notify();
                    None
                }
            }
            _ => None,
        };
        if let Some(action) = action {
            self.category_action(action, window, cx);
        }
        cx.stop_propagation();
    }
}
