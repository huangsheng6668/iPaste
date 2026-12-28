//! 主面板纯状态机与确定性 Reducer（无 IO、无 Store 直接调用）。
//!
//! 核心不变量（Primary UI 计划 Task 1 / Task 3 / Task 5）：
//! - 选中项以不可变 `selected_id: Option<String>` 表达，不重复维护可变索引；
//! - 异步查询结果携带 `request_id`，过期响应绝不覆写当前列表、选中项或加载态；
//! - 删除选中项后自动选中下一个可见项（或末尾项 / None）；
//! - 拖拽取消恢复原序；并发外部排序到达时以权威顺序覆盖；
//! - 快速预览在选区变化或 IME 组合期间不触发，关闭预览不改变选中项。

use ipaste_core::model::{
    Category, CategoryHitGroup, CategoryItem, ClipItem, ClipPage, SearchResult,
};

use crate::keyboard::PanelCommand;
use crate::search::TypeFilter;

pub(crate) const HISTORY_PAGE_LIMIT: usize = 80;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PanelCollection {
    #[default]
    History,
    Category {
        id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DragState {
    pub dragging_id: String,
    pub original_order: Vec<String>,
    pub working_order: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct QuickPreviewState {
    pub pending_item_id: Option<String>,
    pub open_item_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MainPanelState {
    pub search_text: String,
    pub search_request_id: u64,
    pub type_filter: TypeFilter,
    pub collection: PanelCollection,
    pub selected_id: Option<String>,
    pub page: ClipPage,
    pub fallback_groups: Vec<CategoryHitGroup>,
    pub categories: Vec<Category>,
    pub category_items: Vec<CategoryItem>,
    pub category_order: Vec<String>,
    pub scroll_anchor: usize,
    pub page_step: usize,
    pub loading: bool,
    pub loading_more: bool,
    pub error: Option<String>,
    pub toast: Option<String>,
    pub is_append_copy_enabled: bool,
    pub is_listening: bool,
    pub drag: Option<DragState>,
    pub quick_preview: QuickPreviewState,
}

impl Default for MainPanelState {
    fn default() -> Self {
        Self {
            search_text: String::new(),
            search_request_id: 0,
            type_filter: TypeFilter::All,
            collection: PanelCollection::History,
            selected_id: None,
            page: ClipPage {
                clips: Vec::new(),
                has_more: false,
                total_count: 0,
                all_count: 0,
                text_count: 0,
                image_count: 0,
            },
            fallback_groups: Vec::new(),
            categories: Vec::new(),
            category_items: Vec::new(),
            category_order: Vec::new(),
            scroll_anchor: 0,
            page_step: 8,
            loading: false,
            loading_more: false,
            error: None,
            toast: None,
            is_append_copy_enabled: false,
            is_listening: true,
            drag: None,
            quick_preview: QuickPreviewState::default(),
        }
    }
}

impl MainPanelState {
    /// 按当前可见视图顺序派生渲染 ID 列表（唯一权威来源，绝不存双份索引）。
    pub fn visible_ids(&self) -> Vec<String> {
        match &self.collection {
            PanelCollection::History => {
                if !self.fallback_groups.is_empty() {
                    self.fallback_groups
                        .iter()
                        .flat_map(|g| g.items.iter().map(|i| i.id.clone()))
                        .collect()
                } else {
                    self.page.clips.iter().map(|c| c.id.clone()).collect()
                }
            }
            PanelCollection::Category { .. } => {
                self.category_items.iter().map(|i| i.id.clone()).collect()
            }
        }
    }

    /// 由 `selected_id` 实时派生当前选中位置。
    pub fn row_count(&self) -> usize {
        match self.collection {
            PanelCollection::Category { .. } => self.category_items.len(),
            PanelCollection::History if self.fallback_groups.is_empty() => self.page.clips.len(),
            PanelCollection::History => self.fallback_groups.iter().map(|g| g.items.len()).sum(),
        }
    }

    pub fn snapshot_at(&self, mut index: usize) -> Option<&CategoryItem> {
        if matches!(self.collection, PanelCollection::Category { .. }) {
            return self.category_items.get(index);
        }
        for group in &self.fallback_groups {
            if index < group.items.len() {
                return group.items.get(index);
            }
            index -= group.items.len();
        }
        None
    }

    pub fn row_id(&self, index: usize) -> Option<&str> {
        if self.collection == PanelCollection::History && self.fallback_groups.is_empty() {
            self.page.clips.get(index).map(|c| c.id.as_str())
        } else {
            self.snapshot_at(index).map(|i| i.id.as_str())
        }
    }

    pub fn selected_index(&self) -> Option<usize> {
        self.row_index(self.selected_id.as_deref()?)
    }

    pub(crate) fn row_index(&self, id: &str) -> Option<usize> {
        match self.collection {
            PanelCollection::Category { .. } => self.category_items.iter().position(|i| i.id == id),
            PanelCollection::History if self.fallback_groups.is_empty() => {
                self.page.clips.iter().position(|i| i.id == id)
            }
            PanelCollection::History => self
                .fallback_groups
                .iter()
                .flat_map(|g| &g.items)
                .position(|i| i.id == id),
        }
    }

    pub fn reconcile_selection(&mut self, previous_index: Option<usize>) {
        if self.selected_index().is_none() {
            let index = previous_index
                .unwrap_or(0)
                .min(self.row_count().saturating_sub(1));
            self.selected_id = self.row_id(index).map(str::to_owned);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PanelEvent {
    SearchTextChanged(String),
    Refresh,
    SelectItem(String),
    SetTypeFilter(TypeFilter),
    Command(PanelCommand),
    LoadMoreHistory,
    HistoryPageLoaded {
        request_id: u64,
        page: ClipPage,
        append: bool,
    },
    SearchResultLoaded {
        request_id: u64,
        result: SearchResult,
        append: bool,
    },
    CategoryItemsLoaded {
        request_id: u64,
        category_id: String,
        items: Vec<CategoryItem>,
    },
    CategoriesLoaded {
        categories: Vec<Category>,
    },
    ClipCapturedAtTop {
        clip: ClipItem,
        total_count: usize,
    },
    RowRemoved {
        id: String,
    },
    LoadError {
        request_id: u64,
        message: String,
    },
    ActionToast(String),
    DismissToast,
    BeginCategoryDrag {
        id: String,
    },
    MoveCategoryDrag {
        to_index: usize,
    },
    CancelCategoryDrag,
    CommitCategoryDrag,
    ExternalCategoryOrderReceived {
        order: Vec<String>,
    },
    ScheduleQuickPreview {
        item_id: String,
        is_composing: bool,
    },
    FireQuickPreview {
        item_id: String,
        is_composing: bool,
    },
    DismissQuickPreview,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PanelEffect {
    QueryHistory {
        request_id: u64,
        offset: usize,
        search: String,
        type_filter: TypeFilter,
    },
    QueryCategory {
        request_id: u64,
        category_id: String,
        search: String,
    },
    FocusSearchInput,
    HidePanel,
    ActivateItem {
        id: String,
        collection: PanelCollection,
    },
    CopyItem {
        id: String,
        collection: PanelCollection,
    },
    DeleteItem {
        id: String,
        collection: PanelCollection,
    },
    OpenViewer {
        id: String,
        collection: PanelCollection,
    },
    PersistCategoryOrder {
        original: Vec<String>,
        order: Vec<String>,
    },
}

/// A different query invalidates all actions on the old selection. Paging is separate.
fn query_current(state: &mut MainPanelState) -> Vec<PanelEffect> {
    state.search_request_id = state.search_request_id.wrapping_add(1);
    state.loading = true;
    state.loading_more = false;
    state.error = None;
    state.quick_preview = QuickPreviewState::default();
    let request_id = state.search_request_id;
    let search = state.search_text.clone();
    vec![match &state.collection {
        PanelCollection::History => PanelEffect::QueryHistory {
            request_id,
            offset: 0,
            search,
            type_filter: state.type_filter,
        },
        PanelCollection::Category { id } => PanelEffect::QueryCategory {
            request_id,
            category_id: id.clone(),
            search,
        },
    }]
}

impl MainPanelState {
    /// The history tab can also show saved snapshots after a search miss.
    pub(crate) fn selected_source(&self) -> Option<PanelCollection> {
        if self.loading || self.error.is_some() {
            return None;
        }
        let selected = self.selected_id.as_ref()?;
        match &self.collection {
            PanelCollection::History if self.fallback_groups.is_empty() => self
                .page
                .clips
                .iter()
                .any(|c| c.id == *selected)
                .then_some(PanelCollection::History),
            PanelCollection::History => self
                .fallback_groups
                .iter()
                .flat_map(|g| &g.items)
                .find(|i| i.id == *selected)
                .map(|i| PanelCollection::Category {
                    id: i.category_id.clone(),
                }),
            PanelCollection::Category { id } => self
                .category_items
                .iter()
                .any(|i| i.id == *selected && i.category_id == *id)
                .then(|| self.collection.clone()),
        }
    }
}

pub fn reduce_panel(state: &mut MainPanelState, event: PanelEvent) -> Vec<PanelEffect> {
    match event {
        PanelEvent::Refresh => query_current(state),
        PanelEvent::SearchTextChanged(text) => {
            state.selected_id = None;
            state.search_text = text;
            query_current(state)
        }
        PanelEvent::SelectItem(id) => {
            if !state.loading && state.row_index(&id).is_some() {
                state.selected_id = Some(id);
                state.quick_preview.pending_item_id = None;
            }
            Vec::new()
        }
        PanelEvent::SetTypeFilter(filter) => {
            if state.type_filter == filter {
                return Vec::new();
            }
            if !matches!(state.collection, PanelCollection::History) {
                return Vec::new();
            }
            state.type_filter = filter;
            query_current(state)
        }
        PanelEvent::Command(cmd) => reduce_command(state, cmd),
        PanelEvent::LoadMoreHistory => trigger_load_more(state),
        PanelEvent::HistoryPageLoaded {
            request_id,
            page,
            append,
        } => {
            if request_id < state.search_request_id {
                return Vec::new();
            }
            let prev_idx = state.selected_index();
            state.loading = false;
            state.loading_more = false;
            state.error = None;
            state.fallback_groups.clear();
            if append {
                merge_history_page(&mut state.page, page);
            } else {
                state.page = page;
                state.scroll_anchor = 0;
            }
            state.reconcile_selection(prev_idx);
            Vec::new()
        }
        PanelEvent::SearchResultLoaded {
            request_id,
            result,
            append,
        } => {
            if request_id < state.search_request_id {
                return Vec::new();
            }
            let prev_idx = state.selected_index();
            state.loading = false;
            state.loading_more = false;
            state.error = None;
            match result {
                SearchResult::History { page } => {
                    state.fallback_groups.clear();
                    if append {
                        merge_history_page(&mut state.page, page);
                    } else {
                        state.page = page;
                        state.scroll_anchor = 0;
                    }
                }
                SearchResult::CategoryHits { groups } => {
                    if append {
                        state.page.has_more = false;
                    } else {
                        state.page.clips.clear();
                        state.page.has_more = false;
                        state.page.total_count = 0;
                        state.scroll_anchor = 0;
                        state.page.text_count = 0;
                        state.page.image_count = 0;
                        state.fallback_groups = groups;
                    }
                }
            }
            state.reconcile_selection(if append { prev_idx } else { Some(0) });
            Vec::new()
        }
        PanelEvent::CategoryItemsLoaded {
            request_id,
            category_id,
            items,
        } => {
            if request_id < state.search_request_id {
                return Vec::new();
            }
            if state.collection != (PanelCollection::Category { id: category_id }) {
                return Vec::new();
            }
            let prev_idx = state.selected_index();
            state.loading = false;
            state.error = None;
            state.category_items = items;
            state.reconcile_selection(prev_idx);
            Vec::new()
        }
        PanelEvent::CategoriesLoaded { categories } => {
            state.drag = None;
            state.category_order = categories.iter().map(|c| c.id.clone()).collect();
            state.categories = categories;
            // 若当前所选分类已被删除，回退到历史
            if let PanelCollection::Category { ref id } = state.collection {
                if !state.categories.iter().any(|c| c.id == *id) {
                    state.collection = PanelCollection::History;
                    state.category_items.clear();
                    state.reconcile_selection(Some(0));
                }
            }
            Vec::new()
        }
        PanelEvent::ClipCapturedAtTop { clip, total_count } => {
            let prev_idx = state.selected_index();
            let added = total_count > state.page.all_count;
            state.page.all_count = total_count;
            if state.search_text.trim().is_empty() {
                if added {
                    if clip.clip_type == "image" {
                        state.page.image_count += 1;
                    } else {
                        state.page.text_count += 1;
                    }
                }
                if crate::search::matches_type(&clip.clip_type, state.type_filter) {
                    if added {
                        state.page.total_count += 1;
                    }
                    // 常驻面板只保留已加载的页。新捕获可以更新列表，只有用户翻页才扩展容量。
                    let rows = &mut state.page.clips;
                    let limit = rows.len().max(HISTORY_PAGE_LIMIT);
                    rows.retain(|c| c.id != clip.id);
                    let index = if clip.is_pinned {
                        0
                    } else {
                        rows.partition_point(|item| item.is_pinned)
                    };
                    if rows.len() == limit {
                        state.page.has_more = true;
                        // 整页都是置顶条目时，新的普通条目应留在下一页。
                        if index == limit {
                            return Vec::new();
                        }
                        rows.pop();
                    }
                    rows.insert(index, clip);
                    if prev_idx.is_some() && state.selected_index().is_none() {
                        // 选中行被推入下一页，不能把删除或粘贴改指向其他条目。
                        state.selected_id = None;
                        state.quick_preview = QuickPreviewState::default();
                        return Vec::new();
                    }
                }
            }
            state.reconcile_selection(prev_idx);
            Vec::new()
        }
        PanelEvent::RowRemoved { id } => {
            let prev_idx = state.selected_index();
            if let Some(pos) = state.page.clips.iter().position(|c| c.id == id) {
                let removed = state.page.clips.remove(pos);
                state.page.total_count = state.page.total_count.saturating_sub(1);
                state.page.all_count = state.page.all_count.saturating_sub(1);
                if removed.clip_type == "image" {
                    state.page.image_count = state.page.image_count.saturating_sub(1);
                } else {
                    state.page.text_count = state.page.text_count.saturating_sub(1);
                }
            }
            state.category_items.retain(|i| i.id != id);
            for group in &mut state.fallback_groups {
                group.items.retain(|i| i.id != id);
            }
            state.fallback_groups.retain(|g| !g.items.is_empty());
            if state.quick_preview.open_item_id.as_deref() == Some(id.as_str()) {
                state.quick_preview.open_item_id = None;
            }
            state.reconcile_selection(prev_idx);
            Vec::new()
        }
        PanelEvent::LoadError {
            request_id,
            message: msg,
        } => {
            if request_id != state.search_request_id {
                return Vec::new();
            }
            if state.loading_more {
                // Only the next page failed. The existing rows still belong to the current scope.
                state.loading_more = false;
                state.toast = Some(msg);
            } else {
                state.loading = false;
                state.error = Some(msg);
            }
            Vec::new()
        }
        PanelEvent::ActionToast(msg) => {
            state.toast = Some(msg);
            Vec::new()
        }
        PanelEvent::DismissToast => {
            state.toast = None;
            Vec::new()
        }
        PanelEvent::BeginCategoryDrag { id } => {
            if state.category_order.iter().any(|c| c == &id) {
                state.drag = Some(DragState {
                    dragging_id: id,
                    original_order: state.category_order.clone(),
                    working_order: state.category_order.clone(),
                });
            }
            Vec::new()
        }
        PanelEvent::MoveCategoryDrag { to_index } => {
            if let Some(ref mut drag) = state.drag {
                if let Some(pos) = drag
                    .working_order
                    .iter()
                    .position(|x| x == &drag.dragging_id)
                {
                    let item = drag.working_order.remove(pos);
                    let clamped = to_index.min(drag.working_order.len());
                    drag.working_order.insert(clamped, item);
                    state.category_order = drag.working_order.clone();
                }
            }
            Vec::new()
        }
        PanelEvent::CancelCategoryDrag => {
            if let Some(drag) = state.drag.take() {
                state.category_order = drag.original_order;
            }
            Vec::new()
        }
        PanelEvent::CommitCategoryDrag => {
            if let Some(drag) = state.drag.take() {
                // Keep navigation on the committed order until the write completes.
                state.category_order = drag.original_order.clone();
                return vec![PanelEffect::PersistCategoryOrder {
                    original: drag.original_order,
                    order: drag.working_order,
                }];
            }
            Vec::new()
        }
        PanelEvent::ExternalCategoryOrderReceived { order } => {
            // 并发外部排序到达：取消本地草稿拖拽并采用权威顺序
            state.drag = None;
            state.category_order = order;
            Vec::new()
        }
        PanelEvent::ScheduleQuickPreview {
            item_id,
            is_composing,
        } => {
            if !is_composing && state.selected_id.as_deref() == Some(item_id.as_str()) {
                state.quick_preview.pending_item_id = Some(item_id);
            }
            Vec::new()
        }
        PanelEvent::FireQuickPreview {
            item_id,
            is_composing,
        } => {
            if !is_composing
                && state.quick_preview.pending_item_id.as_deref() == Some(item_id.as_str())
                && state.selected_id.as_deref() == Some(item_id.as_str())
            {
                state.quick_preview.pending_item_id = None;
                state.quick_preview.open_item_id = Some(item_id);
            }
            Vec::new()
        }
        PanelEvent::DismissQuickPreview => {
            state.quick_preview.pending_item_id = None;
            state.quick_preview.open_item_id = None;
            Vec::new()
        }
    }
}

fn can_load_more_history(state: &MainPanelState) -> bool {
    matches!(state.collection, PanelCollection::History)
        && state.fallback_groups.is_empty()
        && state.page.has_more
        && state.error.is_none()
        && !state.loading
        && !state.loading_more
}

fn trigger_load_more(state: &mut MainPanelState) -> Vec<PanelEffect> {
    if !can_load_more_history(state) {
        return Vec::new();
    }
    state.loading_more = true;
    state.error = None;
    state.search_request_id = state.search_request_id.wrapping_add(1);
    vec![PanelEffect::QueryHistory {
        request_id: state.search_request_id,
        offset: state.page.clips.len(),
        search: state.search_text.clone(),
        type_filter: state.type_filter,
    }]
}

fn merge_history_page(current: &mut ClipPage, incoming: ClipPage) {
    // Keep the deduplication set bounded by one incoming page, even after
    // scrolling through thousands of rows. The first copy of each ID wins.
    let mut pending: std::collections::HashSet<_> =
        incoming.clips.iter().map(|c| c.id.clone()).collect();
    for clip in &current.clips {
        pending.remove(&clip.id);
        if pending.is_empty() {
            break;
        }
    }
    let appended_any = !pending.is_empty();
    let mut merged = std::mem::take(&mut current.clips);
    merged.extend(
        incoming
            .clips
            .into_iter()
            .filter(|clip| pending.remove(&clip.id)),
    );
    *current = ClipPage {
        clips: merged,
        has_more: incoming.has_more && appended_any,
        ..incoming
    };
}

fn reduce_command(state: &mut MainPanelState, cmd: PanelCommand) -> Vec<PanelEffect> {
    match cmd {
        PanelCommand::Move { delta } => {
            let len = state.row_count();
            if len == 0 {
                state.selected_id = None;
                return Vec::new();
            }
            let cur = state.selected_index().unwrap_or(0) as i32;
            let raw_next = cur + delta;
            let has_more_history = matches!(state.collection, PanelCollection::History)
                && state.fallback_groups.is_empty()
                && state.page.has_more;
            let next = if has_more_history && delta > 0 && raw_next >= len as i32 {
                // 仍有下一页时向下到达末尾不回绕到顶部，停留在末尾并立即加载下一页
                len.saturating_sub(1)
            } else {
                raw_next.rem_euclid(len as i32) as usize
            };
            state.selected_id = state.row_id(next).map(str::to_owned);
            state.quick_preview.pending_item_id = None;
            if delta > 0 && next.saturating_add(10) >= len {
                return trigger_load_more(state);
            }
            Vec::new()
        }
        PanelCommand::PageMove { delta } => {
            let len = state.row_count();
            if len == 0 {
                state.selected_id = None;
                return Vec::new();
            }
            let step = state.page_step.max(1) as i32;
            let cur = state.selected_index().unwrap_or(0) as i32;
            let next =
                (cur + delta.saturating_mul(step)).clamp(0, len.saturating_sub(1) as i32) as usize;
            state.selected_id = state.row_id(next).map(str::to_owned);
            state.quick_preview.pending_item_id = None;
            if delta > 0 && next.saturating_add(10) >= len {
                return trigger_load_more(state);
            }
            Vec::new()
        }
        PanelCommand::Activate
        | PanelCommand::Copy
        | PanelCommand::Delete
        | PanelCommand::OpenViewer => {
            let Some(collection) = state.selected_source() else {
                return Vec::new();
            };
            let Some(id) = state.selected_id.clone() else {
                return Vec::new();
            };
            vec![match cmd {
                PanelCommand::Activate => PanelEffect::ActivateItem { id, collection },
                PanelCommand::Copy => PanelEffect::CopyItem { id, collection },
                PanelCommand::Delete => PanelEffect::DeleteItem { id, collection },
                PanelCommand::OpenViewer => PanelEffect::OpenViewer { id, collection },
                _ => unreachable!(),
            }]
        }
        PanelCommand::ToggleType { delta } => reduce_panel(
            state,
            PanelEvent::SetTypeFilter(state.type_filter.cycle(delta)),
        ),
        PanelCommand::CycleCategory { delta } => {
            let total_tabs = 1 + state.category_order.len();
            let cur_tab = match &state.collection {
                PanelCollection::History => 0,
                PanelCollection::Category { id } => state
                    .category_order
                    .iter()
                    .position(|c| c == id)
                    .map(|idx| idx + 1)
                    .unwrap_or(0),
            };
            let next_tab = (cur_tab as i32 + delta).rem_euclid(total_tabs as i32) as usize;
            select_tab_by_index(state, next_tab)
        }
        PanelCommand::SelectCategoryIndex { index } => select_tab_by_index(state, index),
        PanelCommand::FocusSearch => vec![PanelEffect::FocusSearchInput],
        PanelCommand::Escape => {
            if !state.search_text.is_empty() {
                state.search_text.clear();
                query_current(state)
            } else {
                vec![PanelEffect::HidePanel]
            }
        }
        PanelCommand::Noop => Vec::new(),
    }
}

fn select_tab_by_index(state: &mut MainPanelState, index: usize) -> Vec<PanelEffect> {
    let collection = if index == 0 {
        PanelCollection::History
    } else if let Some(id) = state.category_order.get(index - 1) {
        PanelCollection::Category { id: id.clone() }
    } else {
        return Vec::new();
    };
    if collection != state.collection {
        state.selected_id = None;
        state.category_items.clear();
        state.scroll_anchor = 0;
    }
    state.collection = collection;
    query_current(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_preserve_the_pinned_prefix_and_selected_id() {
        let mut state = MainPanelState::default();
        let pinned = ClipItem {
            is_pinned: true,
            ..mk_clip("pinned")
        };
        for clip in [
            pinned.clone(),
            mk_clip("first"),
            mk_clip("second"),
            mk_clip("first"),
        ] {
            reduce_panel(
                &mut state,
                PanelEvent::ClipCapturedAtTop {
                    clip,
                    total_count: 3,
                },
            );
        }
        assert_eq!(state.row_id(0), Some("pinned"));
        assert_eq!(state.row_id(1), Some("first"));
        assert_eq!(state.row_id(2), Some("second"));
        assert_eq!(state.selected_id.as_deref(), Some("pinned"));
        reduce_panel(
            &mut state,
            PanelEvent::ClipCapturedAtTop {
                clip: pinned,
                total_count: 3,
            },
        );
        assert_eq!(state.row_count(), 3);
        assert_eq!(state.row_id(0), Some("pinned"));
    }

    #[test]
    fn captures_at_a_full_pinned_page_preserve_order_and_next_offset() {
        let mut state = MainPanelState::default();
        let capture = |s: &mut MainPanelState, clip, total_count| {
            reduce_panel(s, PanelEvent::ClipCapturedAtTop { clip, total_count });
        };
        for i in 0..HISTORY_PAGE_LIMIT {
            let mut clip = mk_clip(&i.to_string());
            clip.is_pinned = true;
            capture(&mut state, clip, i + 1);
        }
        let first = state.page.clips[0].clone();
        capture(&mut state, first, HISTORY_PAGE_LIMIT);
        assert!(!state.page.has_more, "重复捕获不能产生空分页");
        let ids = state.visible_ids();
        capture(&mut state, mk_clip("normal"), HISTORY_PAGE_LIMIT + 1);
        assert_eq!(state.visible_ids(), ids);
        assert_eq!(state.page.total_count, HISTORY_PAGE_LIMIT + 1);
        assert!(state.page.has_more);
        assert!(matches!(
            reduce_panel(&mut state, PanelEvent::LoadMoreHistory).as_slice(),
            [PanelEffect::QueryHistory {
                offset: HISTORY_PAGE_LIMIT,
                ..
            }]
        ));
    }

    fn mk_clip(id: &str) -> ClipItem {
        ClipItem {
            id: id.into(),
            clip_type: "text".into(),
            content_hash: format!("hash-{id}"),
            display_name: None,
            preview_text: format!("preview {id}"),
            text: format!("text {id}"),
            source_app: None,
            last_captured_at: "2026-12-20T00:00:00Z".into(),
            favorite_count: 0,
            is_pinned: false,
        }
    }

    fn mk_page(ids: &[&str]) -> ClipPage {
        ClipPage {
            clips: ids.iter().map(|id| mk_clip(id)).collect(),
            has_more: false,
            total_count: ids.len(),
            all_count: ids.len(),
            text_count: ids.len(),
            image_count: 0,
        }
    }

    #[test]
    fn overlapping_pages_keep_the_first_copy_and_stop_when_nothing_is_new() {
        let mut current = mk_page(&["old", "existing"]);
        let mut incoming = mk_page(&["existing", "new", "new", "old", "last"]);
        incoming.has_more = true;
        incoming.clips[2].text = "second copy".into();
        merge_history_page(&mut current, incoming.clone());
        assert_eq!(
            current.clips,
            mk_page(&["old", "existing", "new", "last"]).clips
        );
        assert!(current.has_more);
        merge_history_page(&mut current, incoming);
        assert!(!current.has_more);
        assert_eq!(current.clips.len(), 4);
    }

    #[test]
    fn new_scope_blocks_old_actions_even_on_failure_but_not_during_paging() {
        let mut s = MainPanelState {
            page: mk_page(&["old"]),
            selected_id: Some("old".into()),
            loading_more: true,
            ..Default::default()
        };
        let actions = [
            PanelCommand::Delete,
            PanelCommand::Copy,
            PanelCommand::Activate,
            PanelCommand::OpenViewer,
        ];
        for cmd in actions {
            assert_eq!(reduce_panel(&mut s, PanelEvent::Command(cmd)).len(), 1);
        }
        reduce_panel(
            &mut s,
            PanelEvent::LoadError {
                request_id: 0,
                message: "next page".into(),
            },
        );
        assert!(!s.loading_more && s.error.is_none());
        assert_eq!(s.toast.as_deref(), Some("next page"));
        assert_eq!(
            reduce_panel(&mut s, PanelEvent::Command(PanelCommand::Copy)).len(),
            1
        );
        reduce_panel(&mut s, PanelEvent::SearchTextChanged("new".into()));
        reduce_panel(
            &mut s,
            PanelEvent::LoadError {
                request_id: 0,
                message: "late".into(),
            },
        );
        assert!(s.loading && s.error.is_none());
        for cmd in actions {
            assert!(reduce_panel(&mut s, PanelEvent::Command(cmd)).is_empty());
        }
        reduce_panel(
            &mut s,
            PanelEvent::LoadError {
                request_id: 1,
                message: "current".into(),
            },
        );
        assert!(!s.loading);
        s.page.has_more = true;
        assert!(reduce_panel(&mut s, PanelEvent::LoadMoreHistory).is_empty());
        for cmd in actions {
            assert!(reduce_panel(&mut s, PanelEvent::Command(cmd)).is_empty());
        }
    }

    #[test]
    fn filtered_capture_counts_only_new_content_and_respects_type() {
        let mut s = MainPanelState {
            type_filter: TypeFilter::Image,
            ..Default::default()
        };
        for _ in 0..2 {
            reduce_panel(
                &mut s,
                PanelEvent::ClipCapturedAtTop {
                    clip: mk_clip("text"),
                    total_count: 1,
                },
            );
        }
        assert!(s.visible_ids().is_empty());
        assert_eq!(
            (s.page.all_count, s.page.total_count, s.page.text_count),
            (1, 0, 1)
        );
    }

    #[test]
    fn panel_selection_is_id_not_duplicate_index() {
        let mut state = MainPanelState::default();
        reduce_panel(
            &mut state,
            PanelEvent::HistoryPageLoaded {
                request_id: 0,
                page: mk_page(&["a", "b", "c"]),
                append: false,
            },
        );
        reduce_panel(
            &mut state,
            PanelEvent::Command(PanelCommand::Move { delta: 1 }),
        );
        assert_eq!(state.selected_id.as_deref(), Some("b"));
        assert_eq!(state.selected_index(), Some(1));

        // 顶部新插入一条记录后，selected_id 仍指向 "b"（派生位置变为 2）
        reduce_panel(
            &mut state,
            PanelEvent::ClipCapturedAtTop {
                clip: mk_clip("new-top"),
                total_count: 4,
            },
        );
        assert_eq!(state.selected_id.as_deref(), Some("b"));
        assert_eq!(state.selected_index(), Some(2));
    }

    #[test]
    fn removed_selected_row_selects_next_visible_or_none() {
        let mut state = MainPanelState::default();
        reduce_panel(
            &mut state,
            PanelEvent::HistoryPageLoaded {
                request_id: 0,
                page: mk_page(&["a", "b", "c"]),
                append: false,
            },
        );
        reduce_panel(
            &mut state,
            PanelEvent::Command(PanelCommand::Move { delta: 1 }),
        );
        assert_eq!(state.selected_id.as_deref(), Some("b"));

        // 删除中间项 "b" → 选中下一项 "c"
        reduce_panel(&mut state, PanelEvent::RowRemoved { id: "b".into() });
        assert_eq!(state.selected_id.as_deref(), Some("c"));

        // 删除末尾项 "c" → 回落剩余最后一项 "a"
        reduce_panel(&mut state, PanelEvent::RowRemoved { id: "c".into() });
        assert_eq!(state.selected_id.as_deref(), Some("a"));

        // 删除最后一项 "a" → None
        reduce_panel(&mut state, PanelEvent::RowRemoved { id: "a".into() });
        assert_eq!(state.selected_id, None);
    }

    #[test]
    fn twenty_searches_ignore_out_of_order_pages_and_errors() {
        let mut state = MainPanelState::default();
        for i in 1..=20 {
            reduce_panel(&mut state, PanelEvent::SearchTextChanged(i.to_string()));
        }
        for request_id in (1..=20).rev() {
            let event = if request_id % 2 == 0 {
                PanelEvent::SearchResultLoaded {
                    request_id,
                    result: SearchResult::History {
                        page: mk_page(&[&request_id.to_string()]),
                    },
                    append: false,
                }
            } else {
                PanelEvent::LoadError {
                    request_id,
                    message: "late failure".into(),
                }
            };
            reduce_panel(&mut state, event);
            assert_eq!(state.selected_id.as_deref(), Some("20"));
            assert!(!state.loading && state.error.is_none());
        }
    }

    #[test]
    fn stale_request_result_does_not_replace_rows() {
        let mut state = MainPanelState::default();
        let e1 = reduce_panel(&mut state, PanelEvent::SearchTextChanged("first".into()));
        let req1 = match &e1[0] {
            PanelEffect::QueryHistory { request_id, .. } => *request_id,
            _ => unreachable!(),
        };
        let e2 = reduce_panel(&mut state, PanelEvent::SearchTextChanged("second".into()));
        let req2 = match &e2[0] {
            PanelEffect::QueryHistory { request_id, .. } => *request_id,
            _ => unreachable!(),
        };

        // 较新的 req2 先返回
        reduce_panel(
            &mut state,
            PanelEvent::HistoryPageLoaded {
                request_id: req2,
                page: mk_page(&["fresh-1"]),
                append: false,
            },
        );
        assert_eq!(state.visible_ids(), vec!["fresh-1"]);

        // 迟到的 req1 后返回 → 必须被忽略
        reduce_panel(
            &mut state,
            PanelEvent::HistoryPageLoaded {
                request_id: req1,
                page: mk_page(&["stale-old"]),
                append: false,
            },
        );
        assert_eq!(state.visible_ids(), vec!["fresh-1"]);
        assert_eq!(state.selected_id.as_deref(), Some("fresh-1"));
    }

    #[test]
    fn escape_clears_search_before_hiding() {
        let mut state = MainPanelState::default();
        reduce_panel(&mut state, PanelEvent::SearchTextChanged("hello".into()));

        let first = reduce_panel(&mut state, PanelEvent::Command(PanelCommand::Escape));
        assert_eq!(state.search_text, "");
        assert!(matches!(first[0], PanelEffect::QueryHistory { .. }));

        let second = reduce_panel(&mut state, PanelEvent::Command(PanelCommand::Escape));
        assert_eq!(second, vec![PanelEffect::HidePanel]);
    }

    #[test]
    fn drag_cancel_restores_original_order_and_external_order_wins() {
        let mut state = MainPanelState {
            category_order: vec!["c1".into(), "c2".into(), "c3".into()],
            ..Default::default()
        };

        reduce_panel(
            &mut state,
            PanelEvent::BeginCategoryDrag { id: "c1".into() },
        );
        reduce_panel(&mut state, PanelEvent::MoveCategoryDrag { to_index: 2 });
        assert_eq!(state.category_order, vec!["c2", "c3", "c1"]);

        reduce_panel(&mut state, PanelEvent::CancelCategoryDrag);
        assert_eq!(state.category_order, vec!["c1", "c2", "c3"]);

        // 并发外部排序到达时覆盖未提交拖拽
        reduce_panel(
            &mut state,
            PanelEvent::BeginCategoryDrag { id: "c1".into() },
        );
        reduce_panel(&mut state, PanelEvent::MoveCategoryDrag { to_index: 1 });
        reduce_panel(
            &mut state,
            PanelEvent::ExternalCategoryOrderReceived {
                order: vec!["c3".into(), "c1".into(), "c2".into()],
            },
        );
        assert_eq!(state.category_order, vec!["c3", "c1", "c2"]);
        assert!(state.drag.is_none());
    }

    #[test]
    fn preview_dismiss_does_not_change_selection_and_respects_ime() {
        let mut state = MainPanelState::default();
        reduce_panel(
            &mut state,
            PanelEvent::HistoryPageLoaded {
                request_id: 0,
                page: mk_page(&["a", "b"]),
                append: false,
            },
        );
        assert_eq!(state.selected_id.as_deref(), Some("a"));

        // IME 组合期间不触发快速预览
        reduce_panel(
            &mut state,
            PanelEvent::ScheduleQuickPreview {
                item_id: "a".into(),
                is_composing: true,
            },
        );
        assert_eq!(state.quick_preview.pending_item_id, None);

        // 非组合态正常触发
        reduce_panel(
            &mut state,
            PanelEvent::ScheduleQuickPreview {
                item_id: "a".into(),
                is_composing: false,
            },
        );
        reduce_panel(
            &mut state,
            PanelEvent::FireQuickPreview {
                item_id: "a".into(),
                is_composing: false,
            },
        );
        assert_eq!(state.quick_preview.open_item_id.as_deref(), Some("a"));

        // 关闭预览不改变 selected_id
        reduce_panel(&mut state, PanelEvent::DismissQuickPreview);
        assert_eq!(state.quick_preview.open_item_id, None);
        assert_eq!(state.selected_id.as_deref(), Some("a"));
    }

    #[test]
    fn load_more_appends_next_page_deduplicates_and_keeps_scroll_anchor() {
        let mut state = MainPanelState::default();
        reduce_panel(
            &mut state,
            PanelEvent::HistoryPageLoaded {
                request_id: 0,
                page: ClipPage {
                    clips: vec![mk_clip("1"), mk_clip("2"), mk_clip("3")],
                    has_more: true,
                    total_count: 5,
                    all_count: 5,
                    text_count: 5,
                    image_count: 0,
                },
                append: false,
            },
        );
        state.scroll_anchor = 2;

        let effects = reduce_panel(&mut state, PanelEvent::LoadMoreHistory);
        assert!(state.loading_more);
        assert!(!state.loading);
        let req_id = match &effects[0] {
            PanelEffect::QueryHistory {
                request_id, offset, ..
            } => {
                assert_eq!(*offset, 3);
                *request_id
            }
            _ => unreachable!("expected QueryHistory"),
        };

        // loading_more 期间重复触发应被节流
        assert!(reduce_panel(&mut state, PanelEvent::LoadMoreHistory).is_empty());

        reduce_panel(
            &mut state,
            PanelEvent::HistoryPageLoaded {
                request_id: req_id,
                page: ClipPage {
                    clips: vec![mk_clip("3"), mk_clip("4"), mk_clip("5")],
                    has_more: false,
                    total_count: 5,
                    all_count: 5,
                    text_count: 5,
                    image_count: 0,
                },
                append: true,
            },
        );
        assert!(!state.loading_more);
        assert_eq!(state.scroll_anchor, 2);
        assert_eq!(state.visible_ids(), vec!["1", "2", "3", "4", "5"]);
        assert!(!state.page.has_more);
    }

    #[test]
    fn move_down_and_page_down_trigger_load_more_instead_of_wrapping_when_has_more() {
        let mut state = MainPanelState {
            page_step: 4,
            ..Default::default()
        };
        let ids: Vec<String> = (0..8).map(|i| format!("c{i}")).collect();
        let clips: Vec<ClipItem> = ids.iter().map(|id| mk_clip(id)).collect();
        reduce_panel(
            &mut state,
            PanelEvent::HistoryPageLoaded {
                request_id: 0,
                page: ClipPage {
                    clips,
                    has_more: true,
                    total_count: 20,
                    all_count: 20,
                    text_count: 20,
                    image_count: 0,
                },
                append: false,
            },
        );
        state.selected_id = Some("c7".into());

        // 仍有下一页时向下按不回绕到 c0，并立即触发加载更多
        let effects = reduce_panel(
            &mut state,
            PanelEvent::Command(PanelCommand::Move { delta: 1 }),
        );
        assert_eq!(state.selected_id.as_deref(), Some("c7"));
        assert!(matches!(
            effects.as_slice(),
            [PanelEffect::QueryHistory { offset: 8, .. }]
        ));

        // 重置 loading_more 后用 PageMove 向下同样触发加载更多且不回绕
        state.loading_more = false;
        state.selected_id = Some("c2".into());
        let page_effects = reduce_panel(
            &mut state,
            PanelEvent::Command(PanelCommand::PageMove { delta: 1 }),
        );
        assert_eq!(state.selected_id.as_deref(), Some("c6"));
        assert!(matches!(
            page_effects.as_slice(),
            [PanelEffect::QueryHistory { offset: 8, .. }]
        ));
    }

    #[test]
    fn search_result_pagination_appends_without_wiping_first_page() {
        let mut state = MainPanelState::default();
        let e1 = reduce_panel(&mut state, PanelEvent::SearchTextChanged("key".into()));
        let req1 = match &e1[0] {
            PanelEffect::QueryHistory { request_id, .. } => *request_id,
            _ => unreachable!(),
        };
        reduce_panel(
            &mut state,
            PanelEvent::SearchResultLoaded {
                request_id: req1,
                result: SearchResult::History {
                    page: ClipPage {
                        clips: vec![mk_clip("s1"), mk_clip("s2")],
                        has_more: true,
                        total_count: 4,
                        all_count: 10,
                        text_count: 4,
                        image_count: 0,
                    },
                },
                append: false,
            },
        );
        state.scroll_anchor = 1;

        let e2 = reduce_panel(&mut state, PanelEvent::LoadMoreHistory);
        let req2 = match &e2[0] {
            PanelEffect::QueryHistory {
                request_id, offset, ..
            } => {
                assert_eq!(*offset, 2);
                *request_id
            }
            _ => unreachable!(),
        };
        reduce_panel(
            &mut state,
            PanelEvent::SearchResultLoaded {
                request_id: req2,
                result: SearchResult::History {
                    page: ClipPage {
                        clips: vec![mk_clip("s3"), mk_clip("s4")],
                        has_more: false,
                        total_count: 4,
                        all_count: 10,
                        text_count: 4,
                        image_count: 0,
                    },
                },
                append: true,
            },
        );
        assert_eq!(state.scroll_anchor, 1);
        assert_eq!(state.visible_ids(), vec!["s1", "s2", "s3", "s4"]);
        assert!(!state.page.has_more);
    }

    #[test]
    fn stale_load_more_response_ignored_after_new_search() {
        let mut state = MainPanelState::default();
        reduce_panel(
            &mut state,
            PanelEvent::HistoryPageLoaded {
                request_id: 0,
                page: ClipPage {
                    clips: vec![mk_clip("old-1")],
                    has_more: true,
                    total_count: 2,
                    all_count: 2,
                    text_count: 2,
                    image_count: 0,
                },
                append: false,
            },
        );
        let e_more = reduce_panel(&mut state, PanelEvent::LoadMoreHistory);
        let req_more = match &e_more[0] {
            PanelEffect::QueryHistory { request_id, .. } => *request_id,
            _ => unreachable!(),
        };
        let e_new = reduce_panel(&mut state, PanelEvent::SearchTextChanged("fresh".into()));
        let req_new = match &e_new[0] {
            PanelEffect::QueryHistory { request_id, .. } => *request_id,
            _ => unreachable!(),
        };
        reduce_panel(
            &mut state,
            PanelEvent::HistoryPageLoaded {
                request_id: req_more,
                page: mk_page(&["old-2"]),
                append: true,
            },
        );
        assert!(state.loading);
        assert_eq!(state.visible_ids(), vec!["old-1"]);

        reduce_panel(
            &mut state,
            PanelEvent::SearchResultLoaded {
                request_id: req_new,
                result: SearchResult::History {
                    page: mk_page(&["fresh-1"]),
                },
                append: false,
            },
        );
        assert!(!state.loading);
        assert!(!state.loading_more);
        assert_eq!(state.visible_ids(), vec!["fresh-1"]);
    }
}
