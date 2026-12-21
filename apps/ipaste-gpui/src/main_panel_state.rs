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
    pub fn selected_index(&self) -> Option<usize> {
        let id = self.selected_id.as_deref()?;
        self.visible_ids().iter().position(|x| x == id)
    }

    /// 在列表变化后按不变量修复选中项：若原 ID 仍在可见列表则保持不变，否则选就近项。
    pub fn reconcile_selection(&mut self, previous_index: Option<usize>) {
        let ids = self.visible_ids();
        if ids.is_empty() {
            self.selected_id = None;
            return;
        }
        if let Some(ref cur) = self.selected_id {
            if ids.iter().any(|id| id == cur) {
                return;
            }
        }
        let target_idx = previous_index.unwrap_or(0).min(ids.len().saturating_sub(1));
        self.selected_id = Some(ids[target_idx].clone());
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PanelEvent {
    SearchTextChanged(String),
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
    LoadError(String),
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
        order: Vec<String>,
    },
}

pub fn reduce_panel(state: &mut MainPanelState, event: PanelEvent) -> Vec<PanelEffect> {
    match event {
        PanelEvent::SearchTextChanged(text) => {
            state.search_text = text;
            state.search_request_id = state.search_request_id.wrapping_add(1);
            state.loading = true;
            state.loading_more = false;
            state.error = None;
            state.quick_preview.pending_item_id = None;
            vec![PanelEffect::QueryHistory {
                request_id: state.search_request_id,
                offset: 0,
                search: state.search_text.clone(),
                type_filter: state.type_filter,
            }]
        }
        PanelEvent::SelectItem(id) => {
            if state.visible_ids().iter().any(|x| x == &id) {
                state.selected_id = Some(id);
                state.quick_preview.pending_item_id = None;
            }
            Vec::new()
        }
        PanelEvent::SetTypeFilter(filter) => {
            if state.type_filter == filter {
                return Vec::new();
            }
            state.type_filter = filter;
            state.search_request_id = state.search_request_id.wrapping_add(1);
            state.loading = true;
            state.loading_more = false;
            state.error = None;
            vec![PanelEffect::QueryHistory {
                request_id: state.search_request_id,
                offset: 0,
                search: state.search_text.clone(),
                type_filter: state.type_filter,
            }]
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
                        state.selected_id = None;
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
                        state.selected_id = None;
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
            state.category_items = items;
            state.reconcile_selection(prev_idx);
            Vec::new()
        }
        PanelEvent::CategoriesLoaded { categories } => {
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
            state.page.clips.retain(|c| c.id != clip.id);
            state.page.clips.insert(0, clip);
            state.page.all_count = total_count;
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
        PanelEvent::LoadError(msg) => {
            state.loading = false;
            state.loading_more = false;
            state.error = Some(msg);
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
                state.category_order = drag.working_order.clone();
                return vec![PanelEffect::PersistCategoryOrder {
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
    let incoming_empty = incoming.clips.is_empty();
    let prev_len = current.clips.len();
    let mut merged = std::mem::take(&mut current.clips);
    for clip in incoming.clips {
        if !merged.iter().any(|c| c.id == clip.id) {
            merged.push(clip);
        }
    }
    let appended_any = merged.len() > prev_len;
    *current = ClipPage {
        clips: merged,
        has_more: incoming.has_more && !incoming_empty && appended_any,
        ..incoming
    };
}

fn reduce_command(state: &mut MainPanelState, cmd: PanelCommand) -> Vec<PanelEffect> {
    match cmd {
        PanelCommand::Move { delta } => {
            let ids = state.visible_ids();
            if ids.is_empty() {
                state.selected_id = None;
                return Vec::new();
            }
            let cur = state.selected_index().unwrap_or(0) as i32;
            let raw_next = cur + delta;
            let has_more_history = matches!(state.collection, PanelCollection::History)
                && state.fallback_groups.is_empty()
                && state.page.has_more;
            let next = if has_more_history && delta > 0 && raw_next >= ids.len() as i32 {
                // 仍有下一页时向下到达末尾不回绕到顶部，停留在末尾并立即加载下一页
                ids.len().saturating_sub(1)
            } else {
                raw_next.rem_euclid(ids.len() as i32) as usize
            };
            state.selected_id = Some(ids[next].clone());
            state.quick_preview.pending_item_id = None;
            if delta > 0 && next.saturating_add(10) >= ids.len() {
                return trigger_load_more(state);
            }
            Vec::new()
        }
        PanelCommand::PageMove { delta } => {
            let ids = state.visible_ids();
            if ids.is_empty() {
                state.selected_id = None;
                return Vec::new();
            }
            let step = state.page_step.max(1) as i32;
            let cur = state.selected_index().unwrap_or(0) as i32;
            let next = (cur + delta.saturating_mul(step))
                .clamp(0, ids.len().saturating_sub(1) as i32) as usize;
            state.selected_id = Some(ids[next].clone());
            state.quick_preview.pending_item_id = None;
            if delta > 0 && next.saturating_add(10) >= ids.len() {
                return trigger_load_more(state);
            }
            Vec::new()
        }
        PanelCommand::Activate => {
            if state.loading {
                // 新查询结果尚未到达前不得用旧选中项误执行 Enter
                return Vec::new();
            }
            let Some(id) = state.selected_id.clone() else {
                return Vec::new();
            };
            vec![PanelEffect::ActivateItem {
                id,
                collection: state.collection.clone(),
            }]
        }
        PanelCommand::Copy => {
            let Some(id) = state.selected_id.clone() else {
                return Vec::new();
            };
            vec![PanelEffect::CopyItem {
                id,
                collection: state.collection.clone(),
            }]
        }
        PanelCommand::Delete => {
            let Some(id) = state.selected_id.clone() else {
                return Vec::new();
            };
            vec![PanelEffect::DeleteItem {
                id,
                collection: state.collection.clone(),
            }]
        }
        PanelCommand::OpenViewer => {
            let Some(id) = state.selected_id.clone() else {
                return Vec::new();
            };
            vec![PanelEffect::OpenViewer {
                id,
                collection: state.collection.clone(),
            }]
        }
        PanelCommand::ToggleType { delta } => {
            state.type_filter = state.type_filter.cycle(delta);
            state.search_request_id = state.search_request_id.wrapping_add(1);
            state.loading = true;
            state.loading_more = false;
            vec![PanelEffect::QueryHistory {
                request_id: state.search_request_id,
                offset: 0,
                search: state.search_text.clone(),
                type_filter: state.type_filter,
            }]
        }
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
                state.search_request_id = state.search_request_id.wrapping_add(1);
                state.loading = true;
                state.loading_more = false;
                vec![PanelEffect::QueryHistory {
                    request_id: state.search_request_id,
                    offset: 0,
                    search: String::new(),
                    type_filter: state.type_filter,
                }]
            } else {
                vec![PanelEffect::HidePanel]
            }
        }
        PanelCommand::Noop => Vec::new(),
    }
}

fn select_tab_by_index(state: &mut MainPanelState, index: usize) -> Vec<PanelEffect> {
    if index == 0 {
        state.collection = PanelCollection::History;
        state.search_request_id = state.search_request_id.wrapping_add(1);
        state.loading = true;
        state.loading_more = false;
        return vec![PanelEffect::QueryHistory {
            request_id: state.search_request_id,
            offset: 0,
            search: state.search_text.clone(),
            type_filter: state.type_filter,
        }];
    }
    let Some(cat_id) = state.category_order.get(index - 1).cloned() else {
        return Vec::new();
    };
    state.collection = PanelCollection::Category { id: cat_id.clone() };
    state.search_request_id = state.search_request_id.wrapping_add(1);
    state.loading = true;
    state.loading_more = false;
    state.scroll_anchor = 0;
    vec![PanelEffect::QueryCategory {
        request_id: state.search_request_id,
        category_id: cat_id,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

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
