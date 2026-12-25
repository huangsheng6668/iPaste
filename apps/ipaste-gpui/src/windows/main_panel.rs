//! GPUI 主面板窗口壳（默认 560×620，side 布局 720×620；严格消费 `MainPanelState` 与 `AppCommands`）。

use std::time::{Duration, Instant};

use gpui::{
    div, prelude::*, px, Context, Entity, FocusHandle, Focusable, IntoElement, KeyDownEvent,
    Render, Subscription, Window,
};
use ipaste_core::events::AppEvent;
use ipaste_core::model::{CollectionKind, Language, PanelLayout, PasteRequest};

use crate::app::{
    open_clip_viewer_window_for_item, open_lan_sync_window, open_settings_window_with_runtime,
    open_update_dialog_window_with_hook,
};
use crate::events::EventBus;
use crate::i18n::strings_for;
use crate::keyboard::{command_for, KeyEvent, PanelCommand, PanelContext};
use crate::main_panel_state::{
    reduce_panel, MainPanelState, PanelCollection, PanelEffect, PanelEvent,
};
use crate::services::AppCommands;
use crate::text_input::{TextInputEvent, TextInputWindow};
use crate::theme::{
    ui_font_family, ThemeMode, ThemeTokens, PANEL_DEFAULT_HEIGHT, PANEL_DEFAULT_WIDTH,
    PANEL_SIDE_WIDTH, ROW_HEIGHT,
};
use crate::viewer_state::ViewerHandoff;
use crate::views::main_panel::action_bar::render_action_bar;
use crate::views::main_panel::category_rail::render_category_rail;
use crate::views::main_panel::clip_list::{render_clip_list, ClipListAction, ClipListViewport};
use crate::views::main_panel::clip_row::ClipRowModel;
use crate::views::main_panel::inspector::{render_inspector, InspectorAction};
use crate::views::main_panel::search_bar::{render_search_bar, SearchBarAction, SearchBarState};
use crate::views::main_panel::toast::{render_error_banner, render_toast};
use crate::views::main_panel::type_filter::{render_type_filter, TypeFilterCounts};
use crate::windows::update_dialog::BeforeInstallHook;

const HISTORY_PAGE_LIMIT: usize = 80;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingPageAdvance {
    ScrollRows(usize),
    SelectBy(usize),
}

pub struct MainPanelWindow {
    pub state: MainPanelState,
    pub search_input: Entity<TextInputWindow>,
    panel_focus_handle: FocusHandle,
    pub layout: PanelLayout,
    pub language: Language,
    pub theme_mode: ThemeMode,
    pub last_rendered_row_count: usize,
    layout_override: Option<PanelLayout>,
    bench_start: Option<Instant>,
    bench_emitted: bool,
    last_viewport_height_px: f32,
    measured_list_height_px: Option<f32>,
    pending_page_advance: Option<PendingPageAdvance>,
    next_aux_request_id: u64,
    commands: Option<AppCommands>,
    is_production: bool,
    before_install_hook: Option<BeforeInstallHook>,
    _subscriptions: Vec<Subscription>,
}

impl MainPanelWindow {
    pub fn new(commands: Option<AppCommands>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new_with_options(commands, None, None, window, cx)
    }

    pub fn new_with_options(
        commands: Option<AppCommands>,
        layout_override: Option<PanelLayout>,
        bench_start: Option<Instant>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_runtime(
            commands,
            None,
            false,
            None,
            layout_override,
            bench_start,
            window,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_with_runtime(
        commands: Option<AppCommands>,
        events: Option<EventBus>,
        is_production: bool,
        before_install_hook: Option<BeforeInstallHook>,
        layout_override: Option<PanelLayout>,
        bench_start: Option<Instant>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let panel_focus_handle = cx.focus_handle();
        let search_input = cx.new(|cx| {
            let mut input = TextInputWindow::new(window, cx);
            input.set_close_window_on_escape(false);
            input.set_embedded(true);
            input.set_placeholder(strings_for(Language::ZhCn).search_placeholder);
            input
        });

        let sub = cx.subscribe_in(
            &search_input,
            window,
            |this, _entity, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed(text) => {
                    this.dispatch_and_run(PanelEvent::SearchTextChanged(text.clone()), window, cx);
                }
                TextInputEvent::EscapePressed => {
                    this.dispatch_and_run(PanelEvent::Command(PanelCommand::Escape), window, cx);
                }
                TextInputEvent::BackspaceOnEmpty => {
                    this.dispatch_and_run(PanelEvent::Command(PanelCommand::Delete), window, cx);
                }
                TextInputEvent::Submitted(_) => {
                    this.dispatch_and_run(PanelEvent::Command(PanelCommand::Activate), window, cx);
                }
            },
        );

        let state = MainPanelState {
            search_request_id: commands
                .as_ref()
                .map_or(0, AppCommands::current_query_request_id),
            ..Default::default()
        };

        let mut panel = Self {
            state,
            search_input,
            panel_focus_handle,
            layout: layout_override.unwrap_or(PanelLayout::Top),
            language: Language::ZhCn,
            theme_mode: ThemeMode::System,
            last_rendered_row_count: 0,
            layout_override,
            bench_start,
            bench_emitted: false,
            last_viewport_height_px: 382.0,
            measured_list_height_px: None,
            pending_page_advance: None,
            next_aux_request_id: 1,
            commands,
            is_production,
            before_install_hook,
            _subscriptions: vec![sub],
        };

        if panel.commands.is_some() {
            panel.load_initial_snapshot(window, cx);
        }

        if let Some(bus) = events {
            cx.spawn(async move |this, cx| loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let drained = bus.drain();
                if drained.is_empty() {
                    continue;
                }
                let ok = this.update(cx, |panel, cx| {
                    for ev in drained {
                        match ev {
                            AppEvent::ClipboardCaptured { clip, total_count }
                                if panel.state.search_text.is_empty() =>
                            {
                                panel.dispatch(
                                    PanelEvent::ClipCapturedAtTop { clip, total_count },
                                    cx,
                                );
                            }
                            AppEvent::SettingsUpdated { settings } => {
                                panel.language = settings.language;
                                if panel.layout_override.is_none() {
                                    panel.layout = settings.panel_layout;
                                }
                                cx.notify();
                            }
                            _ => {}
                        }
                    }
                });
                if ok.is_err() {
                    break;
                }
            })
            .detach();
        }

        panel
    }

    fn load_initial_snapshot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cmds) = self.commands.clone() else {
            return;
        };
        let init_req_id = self.state.search_request_id;
        let task = cmds.snapshot();
        cx.spawn_in(window, async move |this, cx| {
            let outcome = task.await;
            let _ = this.update_in(cx, |panel, window, cx| match outcome {
                Ok(snap) => {
                    if panel.layout_override.is_none() {
                        panel.layout = snap.settings.panel_layout;
                    }
                    panel.language = snap.settings.language;
                    let loaded_count = snap.page.clips.len();
                    panel.dispatch(
                        PanelEvent::CategoriesLoaded {
                            categories: snap.categories,
                        },
                        cx,
                    );
                    panel.dispatch(
                        PanelEvent::HistoryPageLoaded {
                            request_id: init_req_id,
                            page: snap.page,
                            append: false,
                        },
                        cx,
                    );
                    panel.maybe_trigger_load_more(window, cx);
                    if let Some(started) = panel.bench_start {
                        if !panel.bench_emitted {
                            panel.bench_emitted = true;
                            window.on_next_frame(move |window, _cx| {
                                let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
                                println!(
                                    "{{\"event\":\"first_interactive_frame\",\"version\":\"{}\",\"clips_loaded\":{},\"elapsed_ms\":{:.2}}}",
                                    env!("CARGO_PKG_VERSION"),
                                    loaded_count,
                                    elapsed_ms
                                );
                                let _ = std::io::Write::flush(&mut std::io::stdout());
                                window.remove_window();
                            });
                            window.refresh();
                        }
                    }
                }
                Err(err) => {
                    panel.dispatch(PanelEvent::LoadError(err.to_string()), cx);
                }
            });
        })
        .detach();
    }

    pub fn dispatch(&mut self, event: PanelEvent, cx: &mut Context<Self>) -> Vec<PanelEffect> {
        self.state.page_step = self.visible_rows();
        let prev_collection = self.state.collection.clone();
        let should_keep_selection_in_view = matches!(
            &event,
            PanelEvent::SelectItem(_)
                | PanelEvent::Command(PanelCommand::Move { .. } | PanelCommand::PageMove { .. })
                | PanelEvent::RowRemoved { .. }
                | PanelEvent::HistoryPageLoaded { append: false, .. }
                | PanelEvent::SearchResultLoaded { append: false, .. }
                | PanelEvent::CategoryItemsLoaded { .. }
        );
        let effects = reduce_panel(&mut self.state, event);
        self.clamp_scroll_anchor();
        if should_keep_selection_in_view || self.state.collection != prev_collection {
            self.keep_selection_in_view();
        }
        cx.notify();
        effects
    }

    /// 派发状态事件并执行全部异步/窗口副作用（不阻塞主线程）。
    pub fn dispatch_and_run(
        &mut self,
        event: PanelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &event {
            PanelEvent::SearchTextChanged(_)
            | PanelEvent::SetTypeFilter(_)
            | PanelEvent::Command(PanelCommand::ToggleType { .. })
            | PanelEvent::Command(PanelCommand::CycleCategory { .. })
            | PanelEvent::Command(PanelCommand::SelectCategoryIndex { .. })
            | PanelEvent::Command(PanelCommand::Escape) => {
                self.pending_page_advance = None;
            }
            PanelEvent::Command(PanelCommand::PageMove { delta })
                if *delta > 0 && self.is_history_has_more() =>
            {
                let ids_len = self.state.visible_ids().len();
                let cur_idx = self.state.selected_index().unwrap_or(0);
                let step = self.visible_rows().max(1);
                let desired = cur_idx.saturating_add((*delta as usize).saturating_mul(step));
                if desired >= ids_len {
                    self.pending_page_advance = Some(PendingPageAdvance::SelectBy(
                        (desired - ids_len.saturating_sub(1)).clamp(1, step),
                    ));
                }
            }
            PanelEvent::Command(PanelCommand::Move { delta })
                if *delta > 0 && self.is_history_has_more() =>
            {
                let ids_len = self.state.visible_ids().len();
                let cur_idx = self.state.selected_index().unwrap_or(0);
                let desired = cur_idx.saturating_add(*delta as usize);
                if desired >= ids_len {
                    self.pending_page_advance = Some(PendingPageAdvance::SelectBy(
                        (desired - ids_len.saturating_sub(1)).max(1),
                    ));
                }
            }
            _ => {}
        }
        let effects = self.dispatch(event, cx);
        for effect in effects {
            self.run_effect(effect, window, cx);
        }
    }

    fn run_effect(&mut self, effect: PanelEffect, window: &mut Window, cx: &mut Context<Self>) {
        match effect {
            PanelEffect::QueryHistory {
                request_id,
                offset,
                search,
                type_filter,
            } => {
                if search.is_empty() && self.search_input.read(cx).text() != "" {
                    self.search_input.update(cx, |input, cx| {
                        input.set_text("", cx);
                    });
                }
                let Some(cmds) = self.commands.clone() else {
                    return;
                };
                if search.trim().is_empty() {
                    let task = cmds.list_history_page(
                        request_id,
                        offset,
                        HISTORY_PAGE_LIMIT,
                        String::new(),
                        type_filter.as_db_str().to_string(),
                    );
                    cx.spawn_in(window, async move |this, cx| {
                        let outcome = task.await;
                        let _ = this.update_in(cx, |panel, window, cx| match outcome {
                            Ok(Some(page)) => {
                                let append = offset > 0;
                                let prev_len = panel.current_rows().len();
                                panel.dispatch(
                                    PanelEvent::HistoryPageLoaded {
                                        request_id,
                                        page,
                                        append,
                                    },
                                    cx,
                                );
                                if append {
                                    panel.apply_pending_page_advance(prev_len, window, cx);
                                }
                                panel.maybe_trigger_load_more(window, cx);
                            }
                            Ok(None) => {
                                if request_id == panel.state.search_request_id {
                                    panel.state.loading = false;
                                    panel.state.loading_more = false;
                                    panel.pending_page_advance = None;
                                    cx.notify();
                                }
                            }
                            Err(err) => {
                                panel.pending_page_advance = None;
                                panel.dispatch(PanelEvent::LoadError(err.to_string()), cx);
                            }
                        });
                    })
                    .detach();
                } else {
                    let task = cmds.search_with_fallback(
                        request_id,
                        offset,
                        HISTORY_PAGE_LIMIT,
                        search,
                        type_filter.as_db_str().to_string(),
                    );
                    cx.spawn_in(window, async move |this, cx| {
                        let outcome = task.await;
                        let _ = this.update_in(cx, |panel, window, cx| match outcome {
                            Ok(Some(result)) => {
                                let append = offset > 0;
                                let prev_len = panel.current_rows().len();
                                panel.dispatch(
                                    PanelEvent::SearchResultLoaded {
                                        request_id,
                                        result,
                                        append,
                                    },
                                    cx,
                                );
                                if append {
                                    panel.apply_pending_page_advance(prev_len, window, cx);
                                }
                                panel.maybe_trigger_load_more(window, cx);
                            }
                            Ok(None) => {
                                if request_id == panel.state.search_request_id {
                                    panel.state.loading = false;
                                    panel.state.loading_more = false;
                                    panel.pending_page_advance = None;
                                    cx.notify();
                                }
                            }
                            Err(err) => {
                                panel.pending_page_advance = None;
                                panel.dispatch(PanelEvent::LoadError(err.to_string()), cx);
                            }
                        });
                    })
                    .detach();
                }
            }
            PanelEffect::QueryCategory {
                request_id,
                category_id,
            } => {
                let Some(cmds) = self.commands.clone() else {
                    return;
                };
                let task = cmds.list_category_items(category_id.clone());
                cx.spawn(async move |this, cx| {
                    let outcome = task.await;
                    let _ = this.update(cx, |panel, cx| match outcome {
                        Ok(items) => {
                            panel.dispatch(
                                PanelEvent::CategoryItemsLoaded {
                                    request_id,
                                    category_id,
                                    items,
                                },
                                cx,
                            );
                        }
                        Err(err) => {
                            panel.dispatch(PanelEvent::LoadError(err.to_string()), cx);
                        }
                    });
                })
                .detach();
            }
            PanelEffect::FocusSearchInput => {
                let focus_handle = self.search_input.read(cx).focus_handle(cx);
                window.focus(&focus_handle);
            }
            PanelEffect::HidePanel => {
                window.remove_window();
            }
            PanelEffect::ActivateItem { id, .. } => {
                let Some(cmds) = self.commands.clone() else {
                    return;
                };
                let Some(req) = self.build_paste_request(&id) else {
                    return;
                };
                let req_id = self.next_request_id();
                if self.is_production {
                    // 生产模式先关闭浮动面板交还键盘焦点，再由后台线程执行回写剪贴板与自动粘贴
                    window.remove_window();
                    std::mem::drop(cmds.apply_clip(req_id, req));
                    return;
                }
                let task = cmds.apply_clip(req_id, req);
                cx.spawn(async move |this, cx| {
                    let outcome = task.await;
                    let _ = this.update(cx, |panel, cx| match outcome {
                        Ok(res) => {
                            let msg = if res.pasted_to_target {
                                "已粘贴所选片段"
                            } else if res.copied_to_clipboard {
                                "已复制到剪贴板"
                            } else {
                                "隔离 Preview 模式：已模拟操作（未触碰系统剪贴板）"
                            };
                            panel.dispatch(PanelEvent::ActionToast(msg.to_string()), cx);
                        }
                        Err(err) => {
                            panel.dispatch(PanelEvent::ActionToast(err.to_string()), cx);
                        }
                    });
                })
                .detach();
            }
            PanelEffect::CopyItem { id, .. } => {
                let Some(cmds) = self.commands.clone() else {
                    return;
                };
                let Some(req) = self.build_paste_request(&id) else {
                    return;
                };
                let task = cmds.copy_clip_only(req);
                let is_prod = self.is_production;
                cx.spawn(async move |this, cx| {
                    let outcome = task.await;
                    let _ = this.update(cx, |panel, cx| match outcome {
                        Ok(_) => {
                            let msg = if is_prod {
                                "已复制到剪贴板"
                            } else {
                                "隔离 Preview 模式：已模拟复制（未触碰系统剪贴板）"
                            };
                            panel.dispatch(PanelEvent::ActionToast(msg.to_string()), cx);
                        }
                        Err(err) => {
                            panel.dispatch(PanelEvent::ActionToast(err.to_string()), cx);
                        }
                    });
                })
                .detach();
            }
            PanelEffect::DeleteItem { id, collection } => {
                let Some(cmds) = self.commands.clone() else {
                    return;
                };
                let is_category_item = matches!(collection, PanelCollection::Category { .. })
                    || self
                        .state
                        .fallback_groups
                        .iter()
                        .any(|g| g.items.iter().any(|i| i.id == id));
                let task = if is_category_item {
                    cmds.delete_category_item(id.clone())
                } else {
                    cmds.delete_clip(id.clone())
                };
                cx.spawn_in(window, async move |this, cx| {
                    let outcome = task.await;
                    let _ = this.update_in(cx, |panel, window, cx| match outcome {
                        Ok(true) => {
                            panel.dispatch(PanelEvent::RowRemoved { id }, cx);
                            panel.clamp_scroll_anchor();
                            panel.maybe_trigger_load_more(window, cx);
                            panel.dispatch(PanelEvent::ActionToast("已删除记录".to_string()), cx);
                        }
                        Ok(false) => {}
                        Err(err) => {
                            panel.dispatch(PanelEvent::ActionToast(err.to_string()), cx);
                        }
                    });
                })
                .detach();
            }
            PanelEffect::OpenViewer { id, collection } => {
                let kind = match collection {
                    PanelCollection::History => CollectionKind::History,
                    PanelCollection::Category { .. } => CollectionKind::Category,
                };
                let req_id = self.next_request_id();
                let handoff = ViewerHandoff {
                    item_id: id.clone(),
                    collection: kind,
                    original_history_id: matches!(kind, CollectionKind::History).then_some(id),
                    request_id: req_id,
                };
                open_clip_viewer_window_for_item(cx, self.commands.clone(), Some(handoff));
            }
            PanelEffect::PersistCategoryOrder { .. } => {}
        }
    }

    fn next_request_id(&mut self) -> u64 {
        let id = self.next_aux_request_id;
        self.next_aux_request_id = self.next_aux_request_id.wrapping_add(1);
        id
    }

    fn build_paste_request(&self, id: &str) -> Option<PasteRequest> {
        if let Some(clip) = self.state.page.clips.iter().find(|c| c.id == id) {
            return Some(PasteRequest {
                history_id: clip.id.clone(),
                clip_type: clip.clip_type.clone(),
                text: clip.text.clone(),
            });
        }
        if let Some(item) = self.state.category_items.iter().find(|i| i.id == id) {
            return Some(PasteRequest {
                history_id: item.clip_snapshot_id.clone(),
                clip_type: item.clip_type.clone(),
                text: item.text.clone(),
            });
        }
        self.state
            .fallback_groups
            .iter()
            .flat_map(|g| g.items.iter())
            .find(|i| i.id == id)
            .map(|item| PasteRequest {
                history_id: item.clip_snapshot_id.clone(),
                clip_type: item.clip_type.clone(),
                text: item.text.clone(),
            })
    }

    fn visible_rows(&self) -> usize {
        let h = self
            .measured_list_height_px
            .unwrap_or(self.last_viewport_height_px);
        ((h / ROW_HEIGHT).floor() as usize).max(1)
    }

    fn clamp_scroll_anchor(&mut self) {
        let total = self.current_rows().len();
        let max_anchor = total.saturating_sub(self.visible_rows());
        self.state.scroll_anchor = self.state.scroll_anchor.min(max_anchor);
    }

    fn is_history_has_more(&self) -> bool {
        matches!(self.state.collection, PanelCollection::History)
            && self.state.fallback_groups.is_empty()
            && self.state.page.has_more
    }

    fn should_load_more(&self, total_rows: usize) -> bool {
        if !self.is_history_has_more() || self.state.loading || self.state.loading_more {
            return false;
        }
        let near_viewport_end = self.state.scroll_anchor + self.visible_rows() + 10 >= total_rows;
        let near_selection_end = self
            .state
            .selected_index()
            .is_some_and(|idx| idx + 10 >= total_rows);
        near_viewport_end || near_selection_end
    }

    fn maybe_trigger_load_more(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.should_load_more(self.current_rows().len()) {
            self.dispatch_and_run(PanelEvent::LoadMoreHistory, window, cx);
        }
    }

    fn apply_pending_page_advance(
        &mut self,
        prev_len: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(advance) = self.pending_page_advance.take() else {
            return;
        };
        let ids = self.state.visible_ids();
        let new_len = ids.len();
        if new_len <= prev_len {
            return;
        }
        let step = self.visible_rows().max(1);
        match advance {
            PendingPageAdvance::ScrollRows(rows) => {
                let max_anchor = new_len.saturating_sub(step);
                let next = self
                    .state
                    .scroll_anchor
                    .saturating_add(rows)
                    .min(max_anchor);
                if next != self.state.scroll_anchor {
                    self.state.scroll_anchor = next;
                    cx.notify();
                }
            }
            PendingPageAdvance::SelectBy(rows) => {
                let cur = self.state.selected_index().unwrap_or(0);
                let target = cur.saturating_add(rows).min(new_len.saturating_sub(1));
                self.state.selected_id = Some(ids[target].clone());
                self.keep_selection_in_view();
                cx.notify();
            }
        }
        self.maybe_trigger_load_more(window, cx);
    }

    fn keep_selection_in_view(&mut self) {
        let Some(sel_idx) = self.state.selected_index() else {
            return;
        };
        let visible_rows = self.visible_rows();
        if sel_idx < self.state.scroll_anchor {
            self.state.scroll_anchor = sel_idx;
        } else if sel_idx >= self.state.scroll_anchor + visible_rows {
            self.state.scroll_anchor = sel_idx + 1 - visible_rows;
        }
    }

    fn toggle_layout(&mut self, cx: &mut Context<Self>) {
        self.layout = match self.layout {
            PanelLayout::Top => PanelLayout::Side,
            PanelLayout::Side => PanelLayout::Top,
        };
        cx.notify();
    }

    fn toggle_theme(&mut self, system_is_dark: bool, cx: &mut Context<Self>) {
        let currently_dark = self.theme_mode.resolve(system_is_dark).is_dark;
        self.theme_mode = if currently_dark {
            ThemeMode::Light
        } else {
            ThemeMode::Dark
        };
        cx.notify();
    }

    pub fn scroll_list_by(
        &mut self,
        delta_rows: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let total_rows = self.current_rows().len();
        if total_rows == 0 {
            return;
        }
        let visible_rows = self.visible_rows().max(1);
        let max_anchor = total_rows.saturating_sub(visible_rows);
        if delta_rows < 0 {
            self.pending_page_advance = None;
            let next = self
                .state
                .scroll_anchor
                .saturating_sub(delta_rows.unsigned_abs());
            if next != self.state.scroll_anchor {
                self.state.scroll_anchor = next;
                cx.notify();
            }
        } else if delta_rows > 0 {
            let desired = self.state.scroll_anchor.saturating_add(delta_rows as usize);
            let next = desired.min(max_anchor);
            if next != self.state.scroll_anchor {
                self.state.scroll_anchor = next;
                cx.notify();
            }
            if desired > max_anchor && self.is_history_has_more() {
                let shortfall = desired - max_anchor;
                let next_rem = match self.pending_page_advance {
                    Some(PendingPageAdvance::ScrollRows(prev)) => prev.saturating_add(shortfall),
                    _ => shortfall,
                }
                .min(visible_rows);
                self.pending_page_advance = Some(PendingPageAdvance::ScrollRows(next_rem));
            }
            self.maybe_trigger_load_more(window, cx);
        }
    }

    pub fn page_list_by(
        &mut self,
        delta_pages: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let step = self.visible_rows().max(1) as isize;
        if delta_pages < 0 {
            self.scroll_list_by(-step, window, cx);
        } else if delta_pages > 0 {
            self.scroll_list_by(step, window, cx);
        }
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (is_search_target, has_search_selection, is_composing) = {
            let input = self.search_input.read(cx);
            (
                input.focus_handle(cx).is_focused(window),
                input.has_selection(),
                input.is_composing(),
            )
        };
        if is_composing {
            return;
        }

        let mods = &ev.keystroke.modifiers;
        let primary = mods.platform || mods.control;
        let key_str = ev.keystroke.key.as_str();

        if primary && !mods.alt && !mods.shift && key_str == "," {
            open_settings_window_with_runtime(
                cx,
                self.commands.clone(),
                self.before_install_hook.clone(),
            );
            cx.stop_propagation();
            return;
        }
        if primary && !mods.alt && mods.shift && key_str.eq_ignore_ascii_case("l") {
            open_lan_sync_window(cx, self.commands.clone());
            cx.stop_propagation();
            return;
        }
        if primary && !mods.alt && !mods.shift && key_str.eq_ignore_ascii_case("l") {
            self.toggle_layout(cx);
            cx.stop_propagation();
            return;
        }

        // 搜索框聚焦时的 Escape / Enter / Backspace / Delete 已由 TextInputWindow 动作转事件发出，避免重复执行
        if is_search_target
            && (key_str.eq_ignore_ascii_case("escape")
                || key_str.eq_ignore_ascii_case("esc")
                || key_str.eq_ignore_ascii_case("enter")
                || key_str.eq_ignore_ascii_case("return")
                || key_str.eq_ignore_ascii_case("backspace")
                || key_str.eq_ignore_ascii_case("delete"))
        {
            return;
        }

        let ke = KeyEvent {
            key: key_str.to_string(),
            ctrl: mods.control,
            meta: mods.platform,
            alt: mods.alt,
            shift: mods.shift,
        };
        let pctx = PanelContext {
            is_search_target,
            has_search_query: !self.state.search_text.is_empty(),
            has_search_selection,
            is_composing,
        };
        if let Some(cmd) = command_for(&ke, pctx) {
            self.dispatch_and_run(PanelEvent::Command(cmd), window, cx);
            cx.stop_propagation();
        }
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
                            full_text: item.text.clone(),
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
                            full_text: clip.text.clone(),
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
                    full_text: item.text.clone(),
                    timestamp: item.updated_at.clone(),
                    is_pinned: item.is_pinned,
                })
                .collect(),
        }
    }
}

impl Render for MainPanelWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let system_dark = matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        let theme: ThemeTokens = self.theme_mode.resolve(system_dark);
        let strings = strings_for(self.language);
        let zh = matches!(self.language, Language::System | Language::ZhCn);

        // 同步嵌入式搜索框的主题令牌与占位符，不触发冗余重绘循环
        self.search_input.update(cx, |input, _cx| {
            input.sync_theme(theme);
            input.set_placeholder(strings.search_placeholder);
        });
        let search_focused = self
            .search_input
            .read(cx)
            .focus_handle(cx)
            .is_focused(window);

        let rows = self.current_rows();
        let total_rows = rows.len();
        let selected_row = self
            .state
            .selected_id
            .as_deref()
            .and_then(|id| rows.iter().find(|r| r.id == id))
            .cloned();

        let win_bounds = window.bounds().size;
        let win_w = f32::from(win_bounds.width);
        let estimated_h = (f32::from(win_bounds.height) - 210.0 - 28.0).max(ROW_HEIGHT);
        let viewport_h = self.measured_list_height_px.unwrap_or(estimated_h);
        self.last_viewport_height_px = viewport_h;
        self.state.page_step = self.visible_rows();

        let is_history_paged = matches!(self.state.collection, PanelCollection::History)
            && self.state.fallback_groups.is_empty();
        let display_total_count = if is_history_paged {
            self.state.page.total_count.max(total_rows)
        } else {
            total_rows
        };
        let has_more = is_history_paged && self.state.page.has_more;

        let panel_entity_search = cx.entity().downgrade();
        let panel_entity_row = cx.entity().downgrade();
        let panel_entity_tab = cx.entity().downgrade();
        let panel_entity_filter = cx.entity().downgrade();
        let panel_entity_inspector = cx.entity().downgrade();

        let (list_el, rendered_count) = render_clip_list(
            &rows,
            self.state.selected_id.as_deref(),
            ClipListViewport {
                scroll_anchor: self.state.scroll_anchor,
                height_px: viewport_h,
                total_count: display_total_count,
                has_more,
                loading_more: self.state.loading_more,
                has_search: !self.state.search_text.is_empty(),
                zh,
            },
            strings,
            theme,
            move |action, window, cx| {
                let _ = panel_entity_row.update(cx, |panel, cx| match action {
                    ClipListAction::Select(id) => {
                        window.focus(&panel.panel_focus_handle);
                        panel.dispatch_and_run(PanelEvent::SelectItem(id), window, cx);
                    }
                    ClipListAction::Activate(id) => {
                        panel.dispatch_and_run(PanelEvent::SelectItem(id), window, cx);
                        panel.dispatch_and_run(
                            PanelEvent::Command(PanelCommand::Activate),
                            window,
                            cx,
                        );
                    }
                    ClipListAction::ScrollRows(delta) => {
                        panel.scroll_list_by(delta, window, cx);
                    }
                    ClipListAction::PageUp => {
                        panel.page_list_by(-1, window, cx);
                    }
                    ClipListAction::PageDown => {
                        panel.page_list_by(1, window, cx);
                    }
                    ClipListAction::LoadMore => {
                        let rows_len = panel.current_rows().len();
                        let step = panel.visible_rows().max(1);
                        if panel.state.scroll_anchor >= rows_len.saturating_sub(step)
                            && panel.is_history_has_more()
                        {
                            panel.pending_page_advance = Some(PendingPageAdvance::ScrollRows(step));
                        }
                        panel.dispatch_and_run(PanelEvent::LoadMoreHistory, window, cx);
                    }
                    ClipListAction::ViewportResized(h) => {
                        if panel
                            .measured_list_height_px
                            .is_none_or(|prev| (prev - h).abs() >= 2.0)
                        {
                            panel.measured_list_height_px = Some(h);
                            panel.last_viewport_height_px = h;
                            panel.state.page_step = panel.visible_rows();
                            panel.clamp_scroll_anchor();
                            panel.maybe_trigger_load_more(window, cx);
                            cx.notify();
                        }
                    }
                });
            },
        );
        self.last_rendered_row_count = rendered_count;

        let show_inspector = win_w >= 480.0;
        let inspector_width = if self.layout == PanelLayout::Side || win_w >= 660.0 {
            304.0
        } else {
            244.0
        };

        let top_section = div()
            .w_full()
            .bg(theme.surface)
            .border_b_1()
            .border_color(theme.border_hairline)
            .flex()
            .flex_col()
            .child(render_search_bar(
                SearchBarState {
                    input: self.search_input.clone(),
                    has_query: !self.state.search_text.is_empty(),
                    is_focused: search_focused,
                    is_append_copy: self.state.is_append_copy_enabled,
                    is_listening: self.state.is_listening,
                    loading: self.state.loading,
                    layout: self.layout,
                    zh,
                },
                theme,
                move |action, window, cx| {
                    let _ = panel_entity_search.update(cx, |panel, cx| match action {
                        SearchBarAction::ClearSearch => {
                            panel.search_input.update(cx, |input, cx| {
                                input.set_text("", cx);
                            });
                            panel.dispatch_and_run(
                                PanelEvent::SearchTextChanged(String::new()),
                                window,
                                cx,
                            );
                        }
                        SearchBarAction::ToggleAppendCopy => {
                            panel.state.is_append_copy_enabled =
                                !panel.state.is_append_copy_enabled;
                            let msg = if panel.state.is_append_copy_enabled {
                                if zh {
                                    "已开启追加复制模式"
                                } else {
                                    "Append Copy enabled"
                                }
                            } else if zh {
                                "已关闭追加复制模式"
                            } else {
                                "Append Copy disabled"
                            };
                            panel.dispatch(PanelEvent::ActionToast(msg.to_string()), cx);
                            // 追加复制进行中，远端发来的内容只入库、不覆盖剪贴板。
                            if let Some(sync) = panel.commands.as_ref().and_then(|c| c.sync()) {
                                sync.set_append_copy(panel.state.is_append_copy_enabled);
                            }
                        }
                        SearchBarAction::ToggleTheme => {
                            panel.toggle_theme(system_dark, cx);
                        }
                        SearchBarAction::ToggleLayout => {
                            panel.toggle_layout(cx);
                        }
                        SearchBarAction::OpenLanSync => {
                            open_lan_sync_window(cx, panel.commands.clone());
                        }
                        SearchBarAction::OpenUpdates => {
                            open_update_dialog_window_with_hook(
                                cx,
                                panel.before_install_hook.clone(),
                            );
                        }
                        SearchBarAction::OpenSettings => {
                            open_settings_window_with_runtime(
                                cx,
                                panel.commands.clone(),
                                panel.before_install_hook.clone(),
                            );
                        }
                    });
                },
            ))
            .child(render_category_rail(
                &self.state.categories,
                &self.state.collection,
                self.state.page.all_count,
                strings,
                theme,
                move |index, window, cx| {
                    let _ = panel_entity_tab.update(cx, |panel, cx| {
                        window.focus(&panel.panel_focus_handle);
                        panel.dispatch_and_run(
                            PanelEvent::Command(PanelCommand::SelectCategoryIndex { index }),
                            window,
                            cx,
                        );
                    });
                },
            ))
            .when(
                matches!(self.state.collection, PanelCollection::History),
                |el| {
                    el.child(render_type_filter(
                        self.state.type_filter,
                        TypeFilterCounts {
                            all: self.state.page.all_count,
                            text: self.state.page.text_count,
                            image: self.state.page.image_count,
                        },
                        strings,
                        theme,
                        move |filter, window, cx| {
                            let _ = panel_entity_filter.update(cx, |panel, cx| {
                                window.focus(&panel.panel_focus_handle);
                                panel.dispatch_and_run(
                                    PanelEvent::SetTypeFilter(filter),
                                    window,
                                    cx,
                                );
                            });
                        },
                    ))
                },
            );

        div()
            .size_full()
            .track_focus(&self.panel_focus_handle)
            .font_family(ui_font_family())
            .bg(theme.bg_app)
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_key_down(cx.listener(Self::on_key_down))
            .child(top_section)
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
                        el.child(render_inspector(
                            selected_row.as_ref(),
                            inspector_width,
                            zh,
                            theme,
                            move |action, window, cx| {
                                let _ =
                                    panel_entity_inspector.update(cx, |panel, cx| match action {
                                        InspectorAction::Copy => {
                                            panel.dispatch_and_run(
                                                PanelEvent::Command(PanelCommand::Copy),
                                                window,
                                                cx,
                                            );
                                        }
                                        InspectorAction::OpenViewer => {
                                            panel.dispatch_and_run(
                                                PanelEvent::Command(PanelCommand::OpenViewer),
                                                window,
                                                cx,
                                            );
                                        }
                                        InspectorAction::Delete => {
                                            panel.dispatch_and_run(
                                                PanelEvent::Command(PanelCommand::Delete),
                                                window,
                                                cx,
                                            );
                                        }
                                        InspectorAction::Paste => {
                                            panel.dispatch_and_run(
                                                PanelEvent::Command(PanelCommand::Activate),
                                                window,
                                                cx,
                                            );
                                        }
                                    });
                            },
                        ))
                    }),
            )
            .child(render_toast(self.state.toast.as_deref(), theme))
            .child(render_action_bar(strings, zh, theme))
    }
}
