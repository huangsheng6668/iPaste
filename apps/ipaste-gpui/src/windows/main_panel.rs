//! GPUI 主面板窗口壳（默认 560×620，side 布局 720×620；严格消费 `MainPanelState` 与 `AppCommands`）。

mod categories;
mod reuse;

#[cfg(windows)]
pub use reuse::enable_tray_panel_reuse;
pub(crate) use reuse::try_restore;

use std::time::Instant;

use gpui::{
    div, prelude::*, px, Context, Entity, FocusHandle, Focusable, IntoElement, KeyDownEvent,
    Render, Subscription, Window,
};
use ipaste_core::events::AppEvent;
use ipaste_core::model::{CollectionKind, Language, PanelLayout, PanelOpenBehavior, PasteRequest};
use ipaste_core::store::PanelSnapshot;

use crate::app::{
    open_clip_viewer_window_for_item, open_lan_sync_window, open_settings_window_with_runtime,
    open_update_dialog_window_with_hook,
};
use crate::i18n::strings_for;
use crate::keyboard::{command_for, KeyEvent, PanelCommand, PanelContext};
use crate::main_panel_state::{
    reduce_panel, MainPanelState, PanelCollection, PanelEffect, PanelEvent, HISTORY_PAGE_LIMIT,
};
use crate::services::{AppCommands, UiTask};
use crate::text_input::{TextInputEvent, TextInputWindow};
use crate::theme::{
    ui_font_family, ThemeMode, ThemeTokens, PANEL_DEFAULT_HEIGHT, PANEL_DEFAULT_WIDTH,
    PANEL_SIDE_WIDTH, ROW_HEIGHT,
};
use crate::viewer_state::ViewerHandoff;
use crate::views::main_panel::action_bar::render_action_bar;
use crate::views::main_panel::categories::{render_categories, CategoryAction};
use crate::views::main_panel::category_rail::{render_category_rail, CategoryRail};
use crate::views::main_panel::clip_list::{render_clip_list, ClipListAction, ClipListViewport};
use crate::views::main_panel::clip_row::{ClipRowModel, RowStatsCache};
use crate::views::main_panel::inspector::{render_inspector, InspectorAction};
use crate::views::main_panel::search_bar::{render_search_bar, SearchBarAction, SearchBarState};
use crate::views::main_panel::toast::{render_error_banner, render_toast};
use crate::views::main_panel::type_filter::{render_type_filter, TypeFilterCounts};
use crate::windows::update_dialog::BeforeInstallHook;
use ipaste_core::store::categories::CategoryChange;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingPageAdvance {
    ScrollRows(usize),
    SelectBy(usize),
}

#[derive(Clone, Copy)]
pub enum PanelBenchmark {
    Interactions,
    Interactive(Instant),
    Offscreen {
        started: Instant,
        context_ready: Instant,
        gpui_ready: Instant,
        reopened: bool,
        reused: bool,
        reuse_left: u32,
    },
}

/// 每次新建面板单独请求，生命周期只跨越这次开窗，不跨面板复用数据。
pub(crate) struct PanelStartup {
    commands: AppCommands,
    snapshot: UiTask<PanelSnapshot>,
    requested: Instant,
}

impl PanelStartup {
    pub(crate) fn start(commands: AppCommands) -> Self {
        let requested = Instant::now();
        let snapshot = commands.panel_snapshot();
        Self {
            commands,
            snapshot,
            requested,
        }
    }
}

struct OffscreenTimings {
    total_clips: usize,
    reopened: bool,
    reused: bool,
    reuse_left: u32,
    context_ready: Instant,
    gpui_ready: Instant,
    snapshot_started: Instant,
    window_ready: Instant,
    first_draw: bool,
    snapshot_ready: Instant,
    draw_started: Instant,
}

fn millis(start: Instant, end: Instant) -> f64 {
    (end.duration_since(start).as_secs_f64() * 100_000.0).round() / 100.0
}

// Sample only isolated offscreen frames, at the same point before closing
// each window. Do not include the cost of querying Windows in frame timings.
#[cfg(windows)]
fn process_sample() -> Option<serde_json::Value> {
    use windows_sys::Win32::System::{
        ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
        Threading::{
            GetCurrentProcess, GetGuiResources, GetProcessHandleCount, GR_GDIOBJECTS,
            GR_USEROBJECTS,
        },
    };
    let mut memory = PROCESS_MEMORY_COUNTERS_EX::default();
    let mut handles = 0;
    let (gdi, user);
    let bytes = std::mem::size_of_val(&memory) as u32;
    memory.cb = bytes;
    // SAFETY: GetCurrentProcess returns a borrowed pseudo-handle. Windows uses
    // cb to select the EX layout, and both output buffers live through the calls.
    unsafe {
        let process = GetCurrentProcess();
        gdi = GetGuiResources(process, GR_GDIOBJECTS);
        user = GetGuiResources(process, GR_USEROBJECTS);
        if K32GetProcessMemoryInfo(process, (&raw mut memory).cast(), bytes) == 0
            || GetProcessHandleCount(process, &mut handles) == 0
        {
            return None;
        }
    }
    Some(serde_json::json!({
        "private_bytes": memory.PrivateUsage,
        "working_set_bytes": memory.WorkingSetSize,
        "handles": handles,
        "gdi_objects": gdi,
        "user_objects": user,
    }))
}

fn finish_benchmark(
    window: &mut Window,
    cx: &mut gpui::App,
    started: Instant,
    loaded_count: usize,
    offscreen: Option<OffscreenTimings>,
) {
    let finished = Instant::now();
    let mut report = serde_json::json!({
        "event": "first_interactive_frame",
        "version": env!("CARGO_PKG_VERSION"),
        "clips_loaded": loaded_count,
        "elapsed_ms": millis(started, finished),
    });
    let mut reuse_left = 0;
    if let Some(t) = offscreen {
        reuse_left = t.reuse_left;
        report["reused"] = t.reused.into();
        report["event"] = if t.reopened {
            "offscreen_reopen"
        } else {
            "offscreen_frame"
        }
        .into();
        #[cfg(windows)]
        if let Some(sample) = process_sample() {
            report["process"] = sample;
        }
        report["total_clips"] = t.total_clips.into();
        report["context_ms"] = millis(started, t.context_ready).into();
        report["gpui_init_ms"] = millis(t.context_ready, t.gpui_ready).into();
        report["window_ms"] = millis(t.gpui_ready, t.window_ready).into();
        report["snapshot_wait_ms"] = millis(t.window_ready, t.snapshot_ready).into();
        report["first_draw"] = t.first_draw.into();
        report["snapshot_ms"] = millis(t.snapshot_started, t.snapshot_ready).into();
        report["prepare_ms"] = millis(t.snapshot_ready, t.draw_started).into();
        report["draw_ms"] = millis(t.draw_started, finished).into();
    }
    println!("{report}");
    let _ = std::io::Write::flush(&mut std::io::stdout());
    if reuse_left > 0 {
        reuse::repeat_offscreen(window, cx, reuse_left);
    } else {
        window.remove_window();
    }
}

pub struct MainPanelWindow {
    pub state: MainPanelState,
    pub search_input: Entity<TextInputWindow>,
    panel_focus_handle: FocusHandle,
    category_ui: categories::CategoryUi,
    pub layout: PanelLayout,
    pub language: Language,
    pub theme_mode: ThemeMode,
    pub last_rendered_row_count: usize,
    row_stats: RowStatsCache,
    layout_override: Option<PanelLayout>,
    benchmark: Option<PanelBenchmark>,
    bench_loaded: Option<usize>,
    rendered_once: bool,
    pending_reveal: Option<gpui::Task<()>>,
    last_viewport_height_px: f32,
    measured_list_height_px: Option<f32>,
    pending_page_advance: Option<PendingPageAdvance>,
    // Large updates can push the selection into a page we have not fetched yet.
    deferred_selection: Option<String>,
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
            false,
            None,
            layout_override,
            bench_start.map(PanelBenchmark::Interactive),
            window,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_with_runtime(
        commands: Option<AppCommands>,
        is_production: bool,
        before_install_hook: Option<BeforeInstallHook>,
        layout_override: Option<PanelLayout>,
        benchmark: Option<PanelBenchmark>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::from_startup(
            commands.map(PanelStartup::start),
            is_production,
            before_install_hook,
            layout_override,
            benchmark,
            window,
            cx,
        )
    }

    pub(crate) fn from_startup(
        startup: Option<PanelStartup>,
        is_production: bool,
        before_install_hook: Option<BeforeInstallHook>,
        layout_override: Option<PanelLayout>,
        benchmark: Option<PanelBenchmark>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (commands, pending) = match startup {
            Some(PanelStartup {
                commands,
                snapshot,
                requested,
            }) => (Some(commands), Some((snapshot, requested))),
            None => (None, None),
        };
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
            |this, input, event: &TextInputEvent, window, cx| {
                if this.category_ui.page.is_some() {
                    return;
                }
                // GPUI can deliver multiple edits from one update together. Ignore
                // superseded text without imposing a timer on normal typing. During
                // IME composition the committed text may differ from the preedit.
                let live = input.read(cx);
                // Committed text must reach the query even on blur. Commands,
                // however, only belong to the field that still has focus.
                if !matches!(event, TextInputEvent::Changed(_))
                    && (!live.accepts_input(window) || live.is_composing())
                {
                    return;
                }
                match event {
                    TextInputEvent::Changed(text) => {
                        if (!live.is_composing() && live.text() != text)
                            || (this.state.loading && this.state.search_text == *text)
                        {
                            return;
                        }
                        this.dispatch_and_run(
                            PanelEvent::SearchTextChanged(text.clone()),
                            window,
                            cx,
                        );
                    }
                    TextInputEvent::EscapePressed => {
                        this.dispatch_and_run(
                            PanelEvent::Command(PanelCommand::Escape),
                            window,
                            cx,
                        );
                    }
                    TextInputEvent::BackspaceOnEmpty => {
                        if !live.text().is_empty() || !this.state.search_text.is_empty() {
                            return;
                        }
                        this.dispatch_and_run(
                            PanelEvent::Command(PanelCommand::Delete),
                            window,
                            cx,
                        );
                    }
                    TextInputEvent::Submitted(text) => {
                        if live.text() != text || this.state.search_text != *text {
                            return;
                        }
                        this.dispatch_and_run(
                            PanelEvent::Command(PanelCommand::Activate),
                            window,
                            cx,
                        );
                    }
                }
            },
        );
        let (category_ui, category_sub) = categories::CategoryUi::new(window, cx);
        let activation = cx.observe_window_activation(window, |panel, window, _| {
            // Clicking back into a background window does not identify a new
            // paste destination. Never restore an older external application.
            if !window.is_window_active() {
                if let Some(commands) = &mut panel.commands {
                    commands.forget_panel_target();
                }
            }
        });

        let state = MainPanelState {
            is_listening: !commands
                .as_ref()
                .and_then(AppCommands::sync)
                .is_some_and(|s| s.capture_paused()),
            is_append_copy_enabled: commands
                .as_ref()
                .and_then(AppCommands::sync)
                .is_some_and(|s| s.append_enabled()),
            loading: commands.is_some(),
            search_request_id: commands
                .as_ref()
                .map_or(0, AppCommands::current_query_request_id),
            ..Default::default()
        };

        let mut panel = Self {
            state,
            search_input,
            category_ui,
            panel_focus_handle,
            layout: layout_override.unwrap_or(PanelLayout::Top),
            language: Language::ZhCn,
            theme_mode: ThemeMode::System,
            last_rendered_row_count: 0,
            row_stats: RowStatsCache::default(),
            layout_override,
            benchmark,
            bench_loaded: None,
            rendered_once: false,
            pending_reveal: None,
            last_viewport_height_px: 382.0,
            measured_list_height_px: None,
            pending_page_advance: None,
            deferred_selection: None,
            next_aux_request_id: 1,
            commands,
            is_production,
            before_install_hook,
            _subscriptions: vec![sub, category_sub, activation],
        };

        if let Some((task, requested)) = pending {
            panel.load_initial_snapshot(task, requested, window, cx);
        }

        panel
    }

    /// Capture the currently focused external application *before* activating the
    /// existing window. A missing target must replace any previous paste target.
    pub(crate) fn reactivate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commands = self.commands.as_ref().map(AppCommands::for_panel);
        if self.category_ui.page.is_none() {
            window.focus(&self.search_input.read(cx).focus_handle(cx));
        }
        window.activate_window();
    }

    pub fn process_events(
        &mut self,
        batch: Vec<AppEvent>,
        append: bool,
        notice: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut refresh = false;
        let mut reload_categories = false;
        for event in batch {
            match event {
                AppEvent::ClipboardCaptured { clip, total_count } => {
                    if self.state.loading
                        || self.state.loading_more
                        || !self.state.search_text.is_empty()
                        // A full page of pins may have more pinned rows beyond the loaded window.
                        || (self.state.page.has_more && self.state.page.clips.last().is_some_and(|c| c.is_pinned))
                    {
                        refresh = true;
                    } else {
                        self.apply_refresh(PanelEvent::ClipCapturedAtTop { clip, total_count }, cx);
                    }
                }
                AppEvent::ListRefreshRequested { .. } => {
                    refresh = true;
                    reload_categories = true;
                }
                AppEvent::SettingsUpdated { settings } => {
                    self.language = settings.language;
                    if self.layout_override.is_none() {
                        self.layout = settings.panel_layout;
                    }
                    cx.notify();
                }
                _ => {}
            }
        }
        if reload_categories {
            self.reload_categories(window, cx);
        }
        if refresh {
            self.dispatch_and_run(PanelEvent::Refresh, window, cx);
        }
        if let Some(sync) = self.commands.as_ref().and_then(AppCommands::sync) {
            let listening = !sync.capture_paused();
            if self.state.is_listening != listening {
                self.state.is_listening = listening;
                self.show_capture_status(cx);
            }
        }
        if self.state.is_append_copy_enabled != append {
            self.state.is_append_copy_enabled = append;
            cx.notify();
        }
        if let Some(message) = notice {
            self.dispatch(PanelEvent::ActionToast(message.to_owned()), cx);
        }
    }

    fn load_initial_snapshot(
        &mut self,
        task: UiTask<PanelSnapshot>,
        requested: Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let init_req_id = self.state.search_request_id;
        let category_epoch = self.category_ui.epoch;
        let benchmark = self.benchmark.map(|mode| (mode, Instant::now()));
        let apply = move |panel: &mut Self,
                          window: &mut Window,
                          cx: &mut Context<Self>,
                          outcome: Result<PanelSnapshot, ipaste_core::error::AppError>,
                          synchronous: bool| {
            let first_draw = !panel.rendered_once;
            if panel.is_production || outcome.is_err() {
                panel.reveal_if_pending(window, cx);
            } else {
                // For offscreen samples the timed draw below performs the reveal.
                panel.pending_reveal = None;
            }
            match outcome {
                Ok(snap) => {
                    let sample = benchmark.map(|(mode, sent)| (mode, sent, Instant::now()));
                    let total_clips = snap.page.all_count;
                    if panel.layout_override.is_none() {
                        panel.layout = snap.panel_layout;
                    }
                    panel.language = snap.language;
                    let loaded_count = snap.page.clips.len();
                    if panel.category_ui.epoch == category_epoch {
                        panel.apply_categories(snap.categories, window, cx);
                    }
                    panel.dispatch(
                        PanelEvent::HistoryPageLoaded {
                            request_id: init_req_id,
                            page: snap.page,
                            append: false,
                        },
                        cx,
                    );
                    // A user query or explicit tab change wins over a late opening snapshot.
                    if init_req_id == panel.state.search_request_id
                        && category_epoch == panel.category_ui.epoch
                    {
                        panel.restore_opening_category(snap.panel_open_behavior, window, cx);
                    }
                    panel.maybe_trigger_load_more(window, cx);
                    match sample {
                        Some((
                            PanelBenchmark::Offscreen {
                                started,
                                context_ready,
                                gpui_ready,
                                reopened,
                                reused,
                                reuse_left,
                            },
                            window_ready,
                            snapshot_ready,
                        )) => {
                            // 创建窗口或恢复时同步拿到数据，构造函数的调用方会绘制。
                            // 异步回包在此绘制，首帧是否已发生以真实 render 为准。
                            let initial_draw = Instant::now();
                            window.defer(cx, move |window, cx| {
                                let draw_started = if synchronous {
                                    initial_draw
                                } else {
                                    let start = Instant::now();
                                    window.draw(cx).clear();
                                    start
                                };
                                let timings = OffscreenTimings {
                                    total_clips,
                                    reopened,
                                    reused,
                                    reuse_left,
                                    context_ready,
                                    gpui_ready,
                                    snapshot_started: requested,
                                    window_ready,
                                    first_draw,
                                    snapshot_ready,
                                    draw_started,
                                };
                                finish_benchmark(window, cx, started, loaded_count, Some(timings));
                            });
                        }
                        Some((PanelBenchmark::Interactive(_), _, _)) => {
                            panel.bench_loaded = Some(loaded_count);
                            window.refresh();
                        }
                        Some((PanelBenchmark::Interactions, _, _)) | None => {}
                    }
                }
                Err(err) => {
                    if panel.benchmark.is_some() {
                        eprintln!("基准测试无法加载初始快照：{err}");
                    }
                    panel.dispatch(
                        PanelEvent::LoadError {
                            request_id: init_req_id,
                            message: err.to_string(),
                        },
                        cx,
                    );
                }
            }
        };
        // 非阻塞地取一次结果。仍在读取时照常显示加载态并异步等待原任务，不再发第二次查询。
        if let Some(outcome) = task.try_recv() {
            apply(self, window, cx, outcome, true);
        } else {
            cx.spawn_in(window, async move |this, cx| {
                let outcome = task.await;
                let _ = this.update_in(cx, |panel, window, cx| {
                    apply(panel, window, cx, outcome, false)
                });
            })
            .detach();
        }
    }

    fn restore_opening_category(
        &mut self,
        behavior: PanelOpenBehavior,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(commands) = &self.commands else {
            return;
        };
        let Some(last) = commands.last_panel_category() else {
            return;
        };
        let index = self.state.category_order.iter().position(|id| *id == last);
        if let (PanelOpenBehavior::LastSelected, Some(index)) = (behavior, index) {
            self.dispatch_and_run(
                PanelEvent::Command(PanelCommand::SelectCategoryIndex { index: index + 1 }),
                window,
                cx,
            );
        } else {
            commands.remember_panel_category(None);
        }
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
        if matches!(
            &event,
            PanelEvent::SelectItem(_)
                | PanelEvent::SearchTextChanged(_)
                | PanelEvent::SetTypeFilter(_)
                | PanelEvent::Command(
                    PanelCommand::Move { .. }
                        | PanelCommand::PageMove { .. }
                        | PanelCommand::ToggleType { .. }
                        | PanelCommand::CycleCategory { .. }
                        | PanelCommand::SelectCategoryIndex { .. }
                        | PanelCommand::Escape
                )
        ) {
            self.deferred_selection = None;
        }
        let categories_loaded = matches!(event, PanelEvent::CategoriesLoaded { .. });
        let effects = reduce_panel(&mut self.state, event);
        if categories_loaded || self.state.collection != prev_collection {
            self.sync_category_scroll();
        }
        if self.state.collection != prev_collection {
            self.deferred_selection = None;
            if let Some(commands) = &self.commands {
                commands.remember_panel_category(match &self.state.collection {
                    PanelCollection::History => None,
                    PanelCollection::Category { id } => Some(id.clone()),
                });
            }
        }
        if let Some(id) = self.deferred_selection.as_deref() {
            self.state.selected_id = if self.state.row_index(id).is_some() {
                self.deferred_selection.take()
            } else {
                None
            };
        }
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
            | PanelEvent::Refresh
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
                let ids_len = self.state.row_count();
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
                let ids_len = self.state.row_count();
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
        let refreshing = matches!(event, PanelEvent::Refresh);
        let effects = self.dispatch(event, cx);
        for effect in effects {
            self.run_effect(effect, refreshing, window, cx);
        }
    }

    /// 滚轮可以把选中行移出视口。后台刷新时分别保留首个可见条目和键盘选择。
    fn apply_refresh(&mut self, event: PanelEvent, cx: &mut Context<Self>) {
        let anchor = self.state.scroll_anchor;
        let top = self.state.row_id(anchor).map(str::to_owned);
        let selected = self.state.selected_id.clone();
        let was_visible = self
            .state
            .selected_index()
            .is_some_and(|index| (anchor..anchor + self.visible_rows()).contains(&index));
        self.dispatch(event, cx);
        self.state.scroll_anchor = if anchor == 0 {
            0
        } else {
            top.as_deref()
                .and_then(|id| self.state.row_index(id))
                .unwrap_or(anchor)
        };
        self.clamp_scroll_anchor();
        // Background updates must not silently retarget the next Delete or Paste.
        if selected.is_some() && self.state.selected_id != selected {
            self.deferred_selection = selected;
            self.state.selected_id = None;
            if self.state.row_count() > 0 {
                let notice = if matches!(self.language, Language::System | Language::ZhCn) {
                    "列表已更新，请重新选择片段"
                } else {
                    "List updated. Select a clip to continue."
                };
                self.dispatch(PanelEvent::ActionToast(notice.to_owned()), cx);
            }
        } else if was_visible {
            self.keep_selection_in_view();
        }
    }

    fn clear_inactive_search(&self, search: &str, cx: &mut Context<Self>) {
        let input = self.search_input.read(cx);
        if search.is_empty() && !input.is_composing() && !input.text().is_empty() {
            self.search_input
                .update(cx, |input, cx| input.set_text("", cx));
        }
    }

    fn run_effect(
        &mut self,
        effect: PanelEffect,
        refreshing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match effect {
            PanelEffect::QueryHistory {
                request_id,
                offset,
                search,
                type_filter,
            } => {
                self.clear_inactive_search(&search, cx);
                let Some(cmds) = self.commands.clone() else {
                    return;
                };
                if search.trim().is_empty() && !refreshing {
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
                            _ if request_id != panel.state.search_request_id => {}
                            Ok(Some(page)) => {
                                let append = offset > 0;
                                let prev_len = panel.state.row_count();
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
                                panel.dispatch(
                                    PanelEvent::LoadError {
                                        request_id,
                                        message: err.to_string(),
                                    },
                                    cx,
                                );
                            }
                        });
                    })
                    .detach();
                } else {
                    let task = if refreshing {
                        let page = &self.state.page;
                        cmds.refresh_history(
                            request_id,
                            page.clips.len().max(HISTORY_PAGE_LIMIT),
                            page.total_count,
                            search,
                            type_filter.as_db_str().to_string(),
                        )
                    } else {
                        cmds.search_with_fallback(
                            request_id,
                            offset,
                            HISTORY_PAGE_LIMIT,
                            search,
                            type_filter.as_db_str().to_string(),
                        )
                    };
                    cx.spawn_in(window, async move |this, cx| {
                        let outcome = task.await;
                        let _ = this.update_in(cx, |panel, window, cx| match outcome {
                            _ if request_id != panel.state.search_request_id => {}
                            Ok(Some(result)) => {
                                let append = offset > 0;
                                let prev_len = panel.state.row_count();
                                let event = PanelEvent::SearchResultLoaded {
                                    request_id,
                                    result,
                                    append,
                                };
                                if refreshing {
                                    panel.apply_refresh(event, cx);
                                } else {
                                    panel.dispatch(event, cx);
                                }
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
                                panel.dispatch(
                                    PanelEvent::LoadError {
                                        request_id,
                                        message: err.to_string(),
                                    },
                                    cx,
                                );
                            }
                        });
                    })
                    .detach();
                }
            }
            PanelEffect::QueryCategory {
                request_id,
                category_id,
                search,
            } => {
                self.clear_inactive_search(&search, cx);
                let Some(cmds) = self.commands.clone() else {
                    return;
                };
                let task = cmds.search_category_items(request_id, category_id.clone(), search);
                cx.spawn(async move |this, cx| {
                    let outcome = task.await;
                    let _ = this.update(cx, |panel, cx| match outcome {
                        _ if request_id != panel.state.search_request_id => {}
                        Ok(None) => {
                            panel.state.loading = false;
                            panel.state.loading_more = false;
                            panel.pending_page_advance = None;
                            cx.notify();
                        }
                        Ok(Some(items)) => {
                            let event = PanelEvent::CategoryItemsLoaded {
                                request_id,
                                category_id,
                                items,
                            };
                            if refreshing {
                                panel.apply_refresh(event, cx);
                            } else {
                                panel.dispatch(event, cx);
                            }
                        }
                        Err(err) => {
                            panel.dispatch(
                                PanelEvent::LoadError {
                                    request_id,
                                    message: err.to_string(),
                                },
                                cx,
                            );
                        }
                    });
                })
                .detach();
            }
            PanelEffect::FocusSearchInput => {
                let focus_handle = self.search_input.read(cx).focus_handle(cx);
                window.focus(&focus_handle);
            }
            PanelEffect::HidePanel => self.dismiss(window, cx),
            PanelEffect::ActivateItem { id, collection } => {
                let Some(cmds) = self.commands.clone() else {
                    return;
                };
                let Some(req) = self.build_paste_request(&id, collection) else {
                    return;
                };
                let req_id = self.next_request_id();
                if self.is_production {
                    // 生产模式先关闭浮动面板交还键盘焦点，再由后台线程执行回写剪贴板与自动粘贴
                    self.dismiss(window, cx);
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
            PanelEffect::CopyItem { id, collection } => {
                let Some(cmds) = self.commands.clone() else {
                    return;
                };
                let Some(req) = self.build_paste_request(&id, collection) else {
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
                let snapshot = matches!(collection, PanelCollection::Category { .. });
                let task = match collection {
                    PanelCollection::Category { id: category_id } => {
                        cmds.delete_category_item(category_id, id.clone())
                    }
                    PanelCollection::History => cmds.delete_clip(id.clone()),
                };
                let request_id = self.state.search_request_id;
                cx.spawn_in(window, async move |this, cx| {
                    let outcome = task.await;
                    let _ = this.update_in(cx, |panel, window, cx| match outcome {
                        Ok(true) if request_id != panel.state.search_request_id => {
                            panel.dispatch_and_run(PanelEvent::Refresh, window, cx);
                        }
                        Ok(true) => {
                            panel.dispatch(PanelEvent::RowRemoved { id }, cx);
                            panel.clamp_scroll_anchor();
                            panel.maybe_trigger_load_more(window, cx);
                            let message = match (snapshot, panel.is_zh()) {
                                (true, true) => "已移出分类",
                                (true, false) => "Removed from category",
                                (false, true) => "已删除记录",
                                (false, false) => "Deleted from history",
                            };
                            panel.dispatch(PanelEvent::ActionToast(message.to_string()), cx);
                        }
                        Ok(false) => panel.dispatch_and_run(PanelEvent::Refresh, window, cx),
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
            PanelEffect::PersistCategoryOrder { original, order } => {
                self.write_category(CategoryChange::Reorder { original, order }, window, cx);
            }
        }
    }

    fn next_request_id(&mut self) -> u64 {
        let id = self.next_aux_request_id;
        self.next_aux_request_id = self.next_aux_request_id.wrapping_add(1);
        id
    }

    fn build_paste_request(&self, id: &str, collection: PanelCollection) -> Option<PasteRequest> {
        match collection {
            PanelCollection::History => {
                self.state
                    .page
                    .clips
                    .iter()
                    .find(|c| c.id == id)
                    .map(|clip| PasteRequest {
                        history_id: clip.id.clone(),
                        clip_type: clip.clip_type.clone(),
                        text: clip.text.clone(),
                    })
            }
            PanelCollection::Category { id: category_id } => {
                let mut items = self
                    .state
                    .category_items
                    .iter()
                    .chain(self.state.fallback_groups.iter().flat_map(|g| &g.items));
                items
                    .find(|i| i.id == id && i.category_id == category_id)
                    .map(|item| PasteRequest {
                        history_id: item.clip_snapshot_id.clone(),
                        clip_type: item.clip_type.clone(),
                        text: item.text.clone(),
                    })
            }
        }
    }

    fn visible_rows(&self) -> usize {
        let h = self
            .measured_list_height_px
            .unwrap_or(self.last_viewport_height_px);
        ((h / ROW_HEIGHT).floor() as usize).max(1)
    }

    fn clamp_scroll_anchor(&mut self) {
        let total = self.state.row_count();
        let max_anchor = total.saturating_sub(self.visible_rows());
        self.state.scroll_anchor = self.state.scroll_anchor.min(max_anchor);
    }

    fn is_history_has_more(&self) -> bool {
        matches!(self.state.collection, PanelCollection::History)
            && self.state.fallback_groups.is_empty()
            && self.state.page.has_more
    }

    fn should_load_more(&self, total_rows: usize) -> bool {
        if !self.is_history_has_more()
            || self.state.loading
            || self.state.loading_more
            || self.state.error.is_some()
        {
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
        if self.should_load_more(self.state.row_count()) {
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
        let new_len = self.state.row_count();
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
                self.state.selected_id = self.state.row_id(target).map(str::to_owned);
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
        let total_rows = self.state.row_count();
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

    fn toggle_capture(&mut self, cx: &mut Context<Self>) {
        let Some(sync) = self.commands.as_ref().and_then(AppCommands::sync) else {
            return;
        };
        sync.set_capture_paused(!sync.capture_paused());
        self.state.is_listening = !sync.capture_paused();
        self.state.is_append_copy_enabled = sync.append_enabled();
        self.show_capture_status(cx);
    }

    fn show_capture_status(&mut self, cx: &mut Context<Self>) {
        let msg = match (self.state.is_listening, self.is_zh()) {
            (false, true) => "捕获已暂停，恢复后只记录新复制的内容",
            (true, true) => "已恢复剪贴板捕获",
            (false, false) => "Paused. Only new copies will be captured after resuming.",
            (true, false) => "Clipboard capture resumed.",
        };
        self.dispatch(PanelEvent::ActionToast(msg.into()), cx);
    }

    fn open_send_picker(&mut self, cx: &mut Context<Self>) {
        let Some(commands) = &self.commands else {
            return;
        };
        let Some(source) = self.state.selected_source() else {
            return;
        };
        let Some(index) = self.state.selected_index() else {
            return;
        };
        let (id, category_id, hash, preview) = match source {
            PanelCollection::History => {
                let clip = &self.state.page.clips[index];
                (&clip.id, None, &clip.content_hash, &clip.preview_text)
            }
            PanelCollection::Category { id } => {
                let Some(item) = self.state.snapshot_at(index) else {
                    return;
                };
                (&item.id, Some(id), &item.content_hash, &item.preview_text)
            }
        };
        let request = ipaste_sync::lan::registry::ManualClip {
            id: id.clone(),
            category_id,
            content_hash: hash.clone(),
        };
        if !crate::windows::send::open(
            cx,
            commands.clone(),
            request,
            preview.chars().take(120).collect(),
            self.is_zh(),
        ) {
            let msg = if self.is_zh() {
                "无法打开设备列表"
            } else {
                "Could not open device list"
            };
            self.dispatch(PanelEvent::ActionToast(msg.into()), cx);
        }
    }

    fn toggle_pin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(commands) = &self.commands else {
            return;
        };
        let Some(source) = self.state.selected_source() else {
            return;
        };
        let Some(index) = self.state.selected_index() else {
            return;
        };
        let task = match source {
            PanelCollection::History => {
                let clip = &self.state.page.clips[index];
                commands.set_history_pinned(clip.id.clone(), !clip.is_pinned)
            }
            PanelCollection::Category { id } => {
                let Some(snapshot) = self.state.snapshot_at(index) else {
                    return;
                };
                commands.set_category_item_pinned(id, snapshot.id.clone(), !snapshot.is_pinned)
            }
        };
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |panel, w, cx| {
                match result {
                    Ok(true) => {}
                    Ok(false) => {
                        let msg = if panel.is_zh() {
                            "记录已移除"
                        } else {
                            "Item no longer exists"
                        };
                        panel.dispatch(PanelEvent::ActionToast(msg.into()), cx);
                    }
                    Err(error) => {
                        panel.dispatch(PanelEvent::ActionToast(error.to_string()), cx);
                        return;
                    }
                }
                panel.dispatch_and_run(PanelEvent::Refresh, w, cx);
            });
        })
        .detach();
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.waiting_to_show() || !self.search_input.read(cx).accepts_window_keys(window) {
            cx.stop_propagation();
            return;
        }
        if self.category_ui.page.is_some() {
            // 分类对话框不能把长按当成第二次确认或关闭。
            if ev.is_held
                && matches!(
                    ev.keystroke.key.as_str(),
                    "enter" | "return" | "escape" | "esc"
                )
            {
                cx.stop_propagation();
                return;
            }
            self.category_key_down(ev, window, cx);
            return;
        }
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

        // 切换捕获、置顶和布局等操作每次按下只执行一次。
        if primary && !mods.alt && !ev.is_held {
            if key_str.eq_ignore_ascii_case("s") && mods.shift {
                self.open_send_picker(cx);
                cx.stop_propagation();
                return;
            }
            if key_str.eq_ignore_ascii_case("p") && mods.shift {
                self.toggle_capture(cx);
                cx.stop_propagation();
                return;
            }
            if key_str == "p" && !mods.shift {
                self.toggle_pin(window, cx);
                cx.stop_propagation();
                return;
            }
            let action = match key_str {
                "s" if !mods.shift => Some(CategoryAction::Save),
                "n" if !mods.shift => Some(CategoryAction::New),
                "m" if mods.shift => Some(CategoryAction::Manage),
                _ => None,
            };
            if let Some(action) = action {
                self.category_action(action, window, cx);
                cx.stop_propagation();
                return;
            }
            if !mods.shift && key_str == "," {
                open_settings_window_with_runtime(
                    cx,
                    self.commands.clone(),
                    self.before_install_hook.clone(),
                );
                cx.stop_propagation();
                return;
            }
            if key_str.eq_ignore_ascii_case("l") {
                if mods.shift {
                    open_lan_sync_window(cx, self.commands.clone());
                } else {
                    self.toggle_layout(cx);
                }
                cx.stop_propagation();
                return;
            }
        }

        // 搜索框聚焦时，这些键由输入框处理，不应再执行外层列表动作。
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
            // 只对导航命令允许自动重复。搜索框中的空格等普通文本不属于面板命令。
            if !ev.is_held
                || matches!(
                    cmd,
                    PanelCommand::Move { .. }
                        | PanelCommand::PageMove { .. }
                        | PanelCommand::CycleCategory { .. }
                        | PanelCommand::ToggleType { .. }
                )
            {
                self.dispatch_and_run(PanelEvent::Command(cmd), window, cx);
            }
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

    fn row_at<'a>(
        state: &'a MainPanelState,
        index: usize,
        cache: &mut RowStatsCache,
    ) -> Option<ClipRowModel<'a>> {
        if state.collection == PanelCollection::History && state.fallback_groups.is_empty() {
            state.page.clips.get(index).map(|clip| ClipRowModel {
                id: &clip.id,
                clip_type: &clip.clip_type,
                title: clip.display_name.as_deref().unwrap_or(&clip.preview_text),
                subtitle: &clip.preview_text,
                full_text: &clip.text,
                stats: cache.analyze(&clip.clip_type, &clip.content_hash, &clip.text),
                timestamp: &clip.last_captured_at,
                is_pinned: clip.is_pinned,
            })
        } else {
            state.snapshot_at(index).map(|item| ClipRowModel {
                id: &item.id,
                clip_type: &item.clip_type,
                title: item.display_name.as_deref().unwrap_or(&item.preview_text),
                subtitle: &item.preview_text,
                full_text: &item.text,
                stats: cache.analyze(&item.clip_type, &item.content_hash, &item.text),
                timestamp: &item.updated_at,
                is_pinned: item.is_pinned,
            })
        }
    }
}

impl Render for MainPanelWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.rendered_once = true;
        // GPUI 的 on_next_frame 在绘制前执行。等已载入数据的帧进入 render，再等下一帧。
        if let (Some(PanelBenchmark::Interactive(started)), Some(count)) =
            (self.benchmark, self.bench_loaded.take())
        {
            window.on_next_frame(move |window, cx| {
                finish_benchmark(window, cx, started, count, None);
            });
        }
        let system_dark = matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        let theme: ThemeTokens = self.theme_mode.resolve(system_dark);
        let strings = strings_for(self.language);
        let zh = self.is_zh();
        let root = div()
            .size_full()
            .track_focus(&self.panel_focus_handle)
            .font_family(ui_font_family())
            .bg(theme.bg_app)
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_key_down(cx.listener(Self::on_key_down));
        if let Some(page) = &self.category_ui.page {
            let input = self.category_ui.input.clone();
            input.update(cx, |input, _| {
                input.sync_theme(theme);
                input.set_placeholder(if zh {
                    "输入分类名称"
                } else {
                    "Category name"
                });
            });
            let panel = cx.entity().downgrade();
            return root.child(render_categories(
                page,
                &self.state.categories,
                input,
                self.category_ui.busy,
                zh,
                theme,
                move |action, window, cx| {
                    let _ = panel.update(cx, |panel, cx| panel.category_action(action, window, cx));
                },
            ));
        }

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

        let total_rows = self.state.row_count();

        let win_bounds = window.bounds().size;
        let win_w = f32::from(win_bounds.width);
        let estimated_h = (f32::from(win_bounds.height) - 210.0 - 28.0).max(ROW_HEIGHT);
        let viewport_h = self.measured_list_height_px.unwrap_or(estimated_h);
        self.last_viewport_height_px = viewport_h;
        self.state.page_step = self.visible_rows();
        let selected_row = self
            .state
            .selected_index()
            .and_then(|i| Self::row_at(&self.state, i, &mut self.row_stats));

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
        let panel_entity_pin = cx.entity().downgrade();
        let panel_entity_send = cx.entity().downgrade();

        let drawn_request = self.state.search_request_id;
        let drawn_id = self.state.selected_id.clone();
        let pin_id = drawn_id.clone();
        let send_id = drawn_id.clone();
        let pin_state = selected_row
            .as_ref()
            .filter(|_| self.state.selected_source().is_some())
            .map(|row| row.is_pinned);
        let (list_el, rendered_count) = render_clip_list(
            total_rows,
            |i| Self::row_at(&self.state, i, &mut self.row_stats),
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
                    ClipListAction::Select(_) | ClipListAction::Activate(_)
                        if panel.state.search_request_id != drawn_request => {}
                    ClipListAction::Select(id) => {
                        window.focus(&panel.panel_focus_handle);
                        panel.dispatch_and_run(PanelEvent::SelectItem(id), window, cx);
                    }
                    ClipListAction::Activate(id) => {
                        panel.dispatch_and_run(PanelEvent::SelectItem(id.clone()), window, cx);
                        if panel.state.selected_id.as_deref() != Some(id.as_str()) {
                            return;
                        }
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
                        let rows_len = panel.state.row_count();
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
                        SearchBarAction::ToggleCapture => panel.toggle_capture(cx),
                        SearchBarAction::ToggleAppendCopy => {
                            if !panel.state.is_listening {
                                return;
                            }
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
                CategoryRail {
                    categories: &self.state.categories,
                    active: &self.state.collection,
                    source: self.state.selected_source(),
                    history_count: self.state.page.all_count,
                    scroll: &self.category_ui.rail,
                    zh,
                },
                strings,
                theme,
                {
                    let selected = drawn_id.clone();
                    move |action, window, cx| {
                        let _ = panel_entity_tab.update(cx, |panel, cx| {
                            if matches!(action, CategoryAction::Save | CategoryAction::Remove)
                                && (drawn_request != panel.state.search_request_id
                                    || panel.state.selected_id != selected)
                            {
                                return;
                            }
                            panel.category_action(action, window, cx);
                        });
                    }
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

        root.child(top_section)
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
                                let _ = panel_entity_inspector.update(cx, |panel, cx| {
                                    if panel.state.search_request_id != drawn_request
                                        || panel.state.selected_id != drawn_id
                                    {
                                        return;
                                    }
                                    match action {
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
                                    }
                                });
                            },
                        ))
                    }),
            )
            .child(render_toast(self.state.toast.as_deref(), theme))
            .child(render_action_bar(
                strings,
                zh,
                theme,
                win_w,
                pin_state,
                move |window, cx| {
                    let _ = panel_entity_pin.update(cx, |panel, cx| {
                        if panel.state.search_request_id == drawn_request
                            && panel.state.selected_id == pin_id
                        {
                            panel.toggle_pin(window, cx);
                        }
                    });
                },
                move |_, cx| {
                    let _ = panel_entity_send.update(cx, |panel, cx| {
                        if panel.state.search_request_id == drawn_request
                            && panel.state.selected_id == send_id
                        {
                            panel.open_send_picker(cx);
                        }
                    });
                },
            ))
    }
}

#[cfg(test)]
mod startup_tests {
    use super::*;
    use crate::app::start_preview_context;
    use gpui::TestAppContext;
    use std::time::Duration;

    #[test]
    fn visible_rows_borrow_large_bodies_in_history_and_categories() {
        let dir = tempfile::tempdir().unwrap();
        let app = start_preview_context(dir.path().to_owned()).unwrap();
        let commands = app.commands();
        commands.seed_demo_if_empty().recv().unwrap();
        let snap = commands.snapshot().recv().unwrap();
        let mut state = MainPanelState {
            page: snap.page,
            ..Default::default()
        };
        state.page.clips[0].text = "中".repeat(512 * 1024);
        let row = MainPanelWindow::row_at(&state, 0, &mut RowStatsCache::default()).unwrap();
        assert!(std::ptr::eq(
            row.full_text,
            state.page.clips[0].text.as_str()
        ));
        let id = snap.categories[0].id.clone();
        state.category_items = commands.list_category_items(id.clone()).recv().unwrap();
        state.collection = PanelCollection::Category { id };
        state.category_items[0].text = "大".repeat(512 * 1024);
        let row = MainPanelWindow::row_at(&state, 0, &mut RowStatsCache::default()).unwrap();
        assert!(std::ptr::eq(
            row.full_text,
            state.category_items[0].text.as_str()
        ));
        app.shutdown();
    }

    #[gpui::test]
    fn ready_snapshot_is_in_the_first_frame_and_not_reused_by_a_new_window(
        cx: &mut TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let app = start_preview_context(dir.path().to_owned()).unwrap();
        let commands = app.commands();
        commands.seed_demo_if_empty().recv().unwrap();
        for expected in [8, 7] {
            let startup = PanelStartup::start(commands.clone());
            // The same worker handles both commands in FIFO order.
            commands.settings().recv().unwrap();
            let (panel, win) = cx.add_window_view(|w, cx| {
                let panel =
                    MainPanelWindow::from_startup(Some(startup), false, None, None, None, w, cx);
                assert!(!panel.state.loading);
                assert_eq!(panel.state.row_count(), expected);
                panel
            });
            let first = win.read(|cx| panel.read(cx).state.page.clips[0].id.clone());
            win.update(|w, _| w.remove_window());
            win.run_until_parked();
            if expected == 8 {
                assert!(commands.delete_clip(first).recv().unwrap());
            }
        }
        app.shutdown();
    }

    #[gpui::test]
    fn slow_snapshot_does_not_block_typing_or_replace_newer_results(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let app = start_preview_context(dir.path().to_owned()).unwrap();
        let commands = app.commands();
        commands.seed_demo_if_empty().recv().unwrap();
        let mut snap = commands.panel_snapshot().recv().unwrap();
        let categories = snap.categories.len();
        assert!(categories > 0);
        // 强制保留上次分类，直到输入和搜索完成后才允许启动快照返回。
        snap.panel_open_behavior = PanelOpenBehavior::LastSelected;
        commands.remember_panel_category(Some(snap.categories[0].id.clone()));
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let startup = PanelStartup {
            commands,
            requested: Instant::now(),
            snapshot: UiTask::spawn_blocking(move || {
                wait.recv_timeout(Duration::from_secs(5))
                    .map_err(|err| err.to_string())?;
                Ok(snap)
            }),
        };
        let (panel, win) = cx.add_window_view(|w, cx| {
            let panel =
                MainPanelWindow::from_startup(Some(startup), false, None, None, None, w, cx);
            assert!(panel.state.loading);
            panel
        });
        let query = "no-record-matches-this-query";
        win.simulate_input(query);
        let deadline = Instant::now() + Duration::from_secs(4);
        let wait_for = |ready: fn(&MainPanelState) -> bool| {
            while !win.read(|cx| ready(&panel.read(cx).state)) {
                assert!(
                    Instant::now() < deadline,
                    "opening or search never completed"
                );
                win.run_until_parked();
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait_for(|s| !s.loading && !s.search_text.is_empty());
        release.send(()).unwrap();
        // The late snapshot must still populate the category rail.
        wait_for(|s| !s.category_order.is_empty());
        win.read(|cx| {
            let state = &panel.read(cx).state;
            assert_eq!(state.category_order.len(), categories);
            assert_eq!(state.collection, PanelCollection::History);
            assert_eq!(state.search_text, query);
            assert_eq!(state.row_count(), 0);
            assert!(state.error.is_none());
        });
        app.shutdown();
    }
}
