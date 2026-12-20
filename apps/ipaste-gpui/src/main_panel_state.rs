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
    pub loading: bool,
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
            loading: false,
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
    HistoryPageLoaded {
        request_id: u64,
        page: ClipPage,
        append: bool,
    },
    SearchResultLoaded {
        request_id: u64,
        result: SearchResult,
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
            state.error = None;
            vec![PanelEffect::QueryHistory {
                request_id: state.search_request_id,
                offset: 0,
                search: state.search_text.clone(),
                type_filter: state.type_filter,
            }]
        }
        PanelEvent::Command(cmd) => reduce_command(state, cmd),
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
            state.error = None;
            state.fallback_groups.clear();
            if append {
                let mut merged = state.page.clips.clone();
                for clip in page.clips {
                    if !merged.iter().any(|c| c.id == clip.id) {
                        merged.push(clip);
                    }
                }
                state.page = ClipPage {
                    clips: merged,
                    ..page
                };
            } else {
                state.page = page;
                state.scroll_anchor = 0;
            }
            state.reconcile_selection(prev_idx);
            Vec::new()
        }
        PanelEvent::SearchResultLoaded { request_id, result } => {
            if request_id < state.search_request_id {
                return Vec::new();
            }
            let prev_idx = state.selected_index();
            state.loading = false;
            state.error = None;
            match result {
                SearchResult::History { page } => {
                    state.fallback_groups.clear();
                    state.page = page;
                }
                SearchResult::CategoryHits { groups } => {
                    state.page.clips.clear();
                    state.page.has_more = false;
                    state.page.total_count = 0;
                    state.fallback_groups = groups;
                }
            }
            state.reconcile_selection(prev_idx);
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
            state.page.clips.retain(|c| c.id != id);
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

fn reduce_command(state: &mut MainPanelState, cmd: PanelCommand) -> Vec<PanelEffect> {
    match cmd {
        PanelCommand::Move { delta } => {
            let ids = state.visible_ids();
            if ids.is_empty() {
                state.selected_id = None;
                return Vec::new();
            }
            let cur = state.selected_index().unwrap_or(0) as i32;
            let next = (cur + delta).rem_euclid(ids.len() as i32) as usize;
            state.selected_id = Some(ids[next].clone());
            state.quick_preview.pending_item_id = None;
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
}
