//! 查看器窗口状态机与安全交接契约（Primary UI 计划 Task 1 / Task 4）。
//!
//! - `ViewerHandoff` 仅携带 `(item_id, collection, original_history_id, request_id)`，
//!   正文与图片由后台按 ID 拉取，绝不通过 URL/argv/存储传递全文；
//! - 代次隔离：窗口重开/关闭竞态下的迟到响应绝不覆盖当前查看器内容；
//! - 草稿未保存时关闭弹窗支持取消并保留窗口与草稿；保存失败保留草稿并提示错误；
//! - 打开期间若条目已被删除，返回结构化错误，不复用其他条目文本。

use ipaste_core::error::AppError;
use ipaste_core::model::{ClipItem, CollectionKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewerHandoff {
    pub item_id: String,
    pub collection: CollectionKind,
    pub original_history_id: Option<String>,
    pub request_id: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ViewerState {
    pub active_handoff: Option<ViewerHandoff>,
    pub loaded_item: Option<ClipItem>,
    pub draft_text: String,
    pub is_dirty: bool,
    pub is_pinned: bool,
    pub loading: bool,
    pub saving: bool,
    pub close_confirm_open: bool,
    pub window_open: bool,
    pub error: Option<String>,
    pub zoom_percent: u16,
    pub rotation_degrees: u16,
}

impl ViewerState {
    pub fn can_save(&self) -> bool {
        self.window_open
            && self.is_dirty
            && !self.loading
            && !self.saving
            && matches!((&self.active_handoff, &self.loaded_item), (Some(h), Some(item))
                if item.id == h.item_id && item.clip_type != "image")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewerEvent {
    Open(ViewerHandoff),
    ItemLoaded {
        request_id: u64,
        result: Result<Option<ClipItem>, AppError>,
    },
    DraftEdited(String),
    SaveRequested,
    SaveCompleted {
        request_id: u64,
        result: Result<ClipItem, AppError>,
    },
    TogglePin,
    ZoomIn,
    ZoomOut,
    ResetZoom,
    RotateClockwise,
    RequestClose,
    CancelClosePrompt,
    ConfirmDiscardAndClose,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewerEffect {
    FetchItem {
        item_id: String,
        collection: CollectionKind,
        request_id: u64,
    },
    SaveDraft {
        item_id: String,
        collection: CollectionKind,
        text: String,
        request_id: u64,
    },
    CloseWindow,
}

pub fn reduce_viewer(state: &mut ViewerState, event: ViewerEvent) -> Vec<ViewerEffect> {
    match event {
        ViewerEvent::Open(handoff) => {
            let effect = ViewerEffect::FetchItem {
                item_id: handoff.item_id.clone(),
                collection: handoff.collection,
                request_id: handoff.request_id,
            };
            state.active_handoff = Some(handoff);
            state.loaded_item = None;
            state.draft_text.clear();
            state.is_dirty = false;
            state.loading = true;
            state.saving = false;
            state.close_confirm_open = false;
            state.window_open = true;
            state.error = None;
            state.zoom_percent = 100;
            state.rotation_degrees = 0;
            vec![effect]
        }
        ViewerEvent::ItemLoaded { request_id, result } => {
            let current_req = state.active_handoff.as_ref().map(|h| h.request_id);
            if current_req != Some(request_id) || !state.window_open {
                return Vec::new();
            }
            if !state.loading {
                return Vec::new();
            }
            state.loading = false;
            match result {
                Ok(Some(item))
                    if state
                        .active_handoff
                        .as_ref()
                        .is_some_and(|h| h.item_id == item.id) =>
                {
                    state.draft_text = item.text.clone();
                    state.loaded_item = Some(item);
                    state.is_dirty = false;
                    state.error = None;
                }
                Ok(_) => {
                    state.loaded_item = None;
                    state.error = Some(AppError::not_found("条目已被删除或不存在").to_string());
                }
                Err(err) => {
                    state.loaded_item = None;
                    state.error = Some(err.to_string());
                }
            }
            Vec::new()
        }
        ViewerEvent::DraftEdited(next_text) => {
            if state.loading
                || !state.window_open
                || state
                    .loaded_item
                    .as_ref()
                    .is_none_or(|i| i.clip_type == "image")
            {
                return Vec::new();
            }
            state.is_dirty = state
                .loaded_item
                .as_ref()
                .is_none_or(|item| item.text != next_text);
            state.draft_text = next_text;
            Vec::new()
        }
        ViewerEvent::SaveRequested => {
            if !state.can_save() {
                return Vec::new();
            }
            let Some(ref handoff) = state.active_handoff else {
                return Vec::new();
            };
            state.saving = true;
            state.error = None;
            vec![ViewerEffect::SaveDraft {
                item_id: handoff.item_id.clone(),
                collection: handoff.collection,
                text: state.draft_text.clone(),
                request_id: handoff.request_id,
            }]
        }
        ViewerEvent::SaveCompleted { request_id, result } => {
            let current_req = state.active_handoff.as_ref().map(|h| h.request_id);
            if current_req != Some(request_id) || !state.window_open || !state.saving {
                return Vec::new();
            }
            state.saving = false;
            match result {
                Ok(updated) => {
                    // A save acknowledgement never owns the live draft.
                    state.is_dirty = state.draft_text != updated.text;
                    state.loaded_item = Some(updated);
                    if !state.is_dirty {
                        state.close_confirm_open = false;
                    }
                    state.error = None;
                }
                Err(err) => {
                    // 保存失败：保留用户草稿与 dirty 标志，绝不丢失编辑内容
                    state.error = Some(err.to_string());
                }
            }
            Vec::new()
        }
        ViewerEvent::TogglePin => {
            state.is_pinned = !state.is_pinned;
            Vec::new()
        }
        ViewerEvent::ZoomIn => {
            state.zoom_percent = (state.zoom_percent.saturating_add(25)).min(400);
            Vec::new()
        }
        ViewerEvent::ZoomOut => {
            state.zoom_percent = (state.zoom_percent.saturating_sub(25)).max(25);
            Vec::new()
        }
        ViewerEvent::ResetZoom => {
            state.zoom_percent = 100;
            Vec::new()
        }
        ViewerEvent::RotateClockwise => {
            state.rotation_degrees = (state.rotation_degrees + 90) % 360;
            Vec::new()
        }
        ViewerEvent::RequestClose => {
            if state.is_dirty {
                state.close_confirm_open = true;
                Vec::new()
            } else {
                state.window_open = false;
                vec![ViewerEffect::CloseWindow]
            }
        }
        ViewerEvent::CancelClosePrompt => {
            state.close_confirm_open = false;
            Vec::new()
        }
        ViewerEvent::ConfirmDiscardAndClose => {
            state.close_confirm_open = false;
            state.is_dirty = false;
            state.window_open = false;
            vec![ViewerEffect::CloseWindow]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_item(id: &str, text: &str) -> ClipItem {
        ClipItem {
            id: id.into(),
            clip_type: "text".into(),
            content_hash: format!("h-{id}"),
            display_name: None,
            preview_text: text.into(),
            text: text.into(),
            source_app: None,
            last_captured_at: "2026-12-20T00:00:00Z".into(),
            favorite_count: 0,
            is_pinned: false,
        }
    }

    #[test]
    fn handoff_fetches_body_not_full_text_and_category_history_ids_are_disjoint() {
        let mut state = ViewerState::default();
        let h_hist = ViewerHandoff {
            item_id: "same-id".into(),
            collection: CollectionKind::History,
            original_history_id: Some("same-id".into()),
            request_id: 1,
        };
        let eff1 = reduce_viewer(&mut state, ViewerEvent::Open(h_hist));
        assert_eq!(
            eff1,
            vec![ViewerEffect::FetchItem {
                item_id: "same-id".into(),
                collection: CollectionKind::History,
                request_id: 1,
            }]
        );

        let h_cat = ViewerHandoff {
            item_id: "same-id".into(),
            collection: CollectionKind::Category,
            original_history_id: None,
            request_id: 2,
        };
        let eff2 = reduce_viewer(&mut state, ViewerEvent::Open(h_cat));
        assert_eq!(
            eff2,
            vec![ViewerEffect::FetchItem {
                item_id: "same-id".into(),
                collection: CollectionKind::Category,
                request_id: 2,
            }]
        );
    }

    #[test]
    fn close_prompt_can_cancel_and_keeps_window() {
        let mut state = ViewerState::default();
        reduce_viewer(
            &mut state,
            ViewerEvent::Open(ViewerHandoff {
                item_id: "1".into(),
                collection: CollectionKind::History,
                original_history_id: Some("1".into()),
                request_id: 1,
            }),
        );
        reduce_viewer(
            &mut state,
            ViewerEvent::ItemLoaded {
                request_id: 1,
                result: Ok(Some(mk_item("1", "original"))),
            },
        );
        reduce_viewer(&mut state, ViewerEvent::DraftEdited("edited draft".into()));
        assert!(state.is_dirty);

        let eff = reduce_viewer(&mut state, ViewerEvent::RequestClose);
        assert!(eff.is_empty());
        assert!(state.close_confirm_open);
        assert!(state.window_open);

        reduce_viewer(&mut state, ViewerEvent::CancelClosePrompt);
        assert!(!state.close_confirm_open);
        assert!(state.window_open);
        assert_eq!(state.draft_text, "edited draft");
    }

    #[test]
    fn save_only_accepts_loaded_dirty_text_and_preserves_later_edits() {
        let mut state = ViewerState::default();
        for mut item in [
            mk_item("wrong", "body"),
            mk_item("id", "photo"),
            mk_item("id", "body"),
        ] {
            reduce_viewer(
                &mut state,
                ViewerEvent::Open(ViewerHandoff {
                    item_id: "id".into(),
                    collection: CollectionKind::History,
                    original_history_id: None,
                    request_id: 7,
                }),
            );
            assert!(reduce_viewer(&mut state, ViewerEvent::SaveRequested).is_empty());
            if item.text == "photo" {
                item.clip_type = "image".into();
            }
            reduce_viewer(
                &mut state,
                ViewerEvent::ItemLoaded {
                    request_id: 7,
                    result: Ok(Some(item.clone())),
                },
            );
            assert!(reduce_viewer(&mut state, ViewerEvent::SaveRequested).is_empty());
            reduce_viewer(&mut state, ViewerEvent::DraftEdited("first".into()));
            let result = reduce_viewer(&mut state, ViewerEvent::SaveRequested);
            if item.id != "id" || item.clip_type == "image" {
                assert!(result.is_empty());
                continue;
            }
            assert_eq!(result.len(), 1);
            assert!(reduce_viewer(&mut state, ViewerEvent::SaveRequested).is_empty());
            reduce_viewer(&mut state, ViewerEvent::DraftEdited("second".into()));
            reduce_viewer(
                &mut state,
                ViewerEvent::SaveCompleted {
                    request_id: 7,
                    result: Ok(mk_item("id", "first")),
                },
            );
            assert!(state.is_dirty);
            assert_eq!(state.draft_text, "second");
            assert_eq!(state.loaded_item.as_ref().unwrap().text, "first");
        }
    }

    #[test]
    fn editor_failed_save_keeps_draft() {
        let mut state = ViewerState::default();
        reduce_viewer(
            &mut state,
            ViewerEvent::Open(ViewerHandoff {
                item_id: "1".into(),
                collection: CollectionKind::History,
                original_history_id: Some("1".into()),
                request_id: 10,
            }),
        );
        reduce_viewer(
            &mut state,
            ViewerEvent::ItemLoaded {
                request_id: 10,
                result: Ok(Some(mk_item("1", "before"))),
            },
        );
        reduce_viewer(&mut state, ViewerEvent::DraftEdited("unsaved edits".into()));
        let _ = reduce_viewer(&mut state, ViewerEvent::SaveRequested);
        reduce_viewer(
            &mut state,
            ViewerEvent::SaveCompleted {
                request_id: 10,
                result: Err(AppError::store("disk full")),
            },
        );
        assert!(state.is_dirty);
        assert_eq!(state.draft_text, "unsaved edits");
        assert!(state
            .error
            .as_deref()
            .is_some_and(|e| e.contains("disk full")));
    }

    #[test]
    fn deleted_item_returns_error() {
        let mut state = ViewerState::default();
        reduce_viewer(
            &mut state,
            ViewerEvent::Open(ViewerHandoff {
                item_id: "gone".into(),
                collection: CollectionKind::History,
                original_history_id: Some("gone".into()),
                request_id: 5,
            }),
        );
        reduce_viewer(
            &mut state,
            ViewerEvent::ItemLoaded {
                request_id: 5,
                result: Ok(None),
            },
        );
        assert!(state.loaded_item.is_none());
        assert!(state.error.is_some());
    }

    #[test]
    fn stale_handoff_generation_is_ignored() {
        let mut state = ViewerState::default();
        reduce_viewer(
            &mut state,
            ViewerEvent::Open(ViewerHandoff {
                item_id: "first".into(),
                collection: CollectionKind::History,
                original_history_id: Some("first".into()),
                request_id: 1,
            }),
        );
        reduce_viewer(
            &mut state,
            ViewerEvent::Open(ViewerHandoff {
                item_id: "second".into(),
                collection: CollectionKind::History,
                original_history_id: Some("second".into()),
                request_id: 2,
            }),
        );
        reduce_viewer(
            &mut state,
            ViewerEvent::ItemLoaded {
                request_id: 2,
                result: Ok(Some(mk_item("second", "new body"))),
            },
        );
        // 迟到的 request_id=1 响应不得覆盖 request_id=2
        reduce_viewer(
            &mut state,
            ViewerEvent::ItemLoaded {
                request_id: 1,
                result: Ok(Some(mk_item("first", "stale body"))),
            },
        );
        assert_eq!(state.draft_text, "new body");
        assert_eq!(
            state.loaded_item.as_ref().map(|i| i.id.as_str()),
            Some("second")
        );
    }
}
