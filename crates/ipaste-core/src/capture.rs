//! 纯领域剪贴板捕获决策与副作用编排端口（无 Tauri / 无 OS 依赖）。
//!
//! 保持与既有 `capture/ports.rs` 完全一致的不变量：
//! `persist → notify → 仅新增且非追加会话时按策略推送给对端`。

use crate::error::AppError;
use crate::model::{CapturedClipboardItem, ClipItem};

/// 捕获结果：区分新增插入、重复刷新（去重）、或跳过。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PersistOutcome {
    pub clip: ClipItem,
    pub total_count: usize,
    pub inserted: bool,
}

/// 剪贴板写入抑制标记：本应用主动写回剪贴板时记录，watcher 命中即跳过防回环。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ClipboardWriteMarker {
    last_hash: Option<String>,
    last_change_id: Option<u64>,
}

impl ClipboardWriteMarker {
    pub fn record(&mut self, content_hash: String, change_id: Option<u64>) {
        self.last_hash = Some(content_hash);
        self.last_change_id = change_id;
    }

    pub fn forget(&mut self) {
        self.last_hash = None;
        self.last_change_id = None;
    }

    /// 命中内部写回标记时返回 true，抑制重复捕获。
    pub fn should_suppress(&self, content_hash: &str, change_id: Option<u64>) -> bool {
        let Some(ref expected_hash) = self.last_hash else {
            return false;
        };
        if expected_hash != content_hash {
            return false;
        }
        match (self.last_change_id, change_id) {
            (Some(a), Some(b)) => a == b,
            _ => true,
        }
    }
}

pub trait CaptureSink: Send + Sync {
    fn persist(&self, item: CapturedClipboardItem) -> Result<PersistOutcome, AppError>;
}

pub trait CaptureNotifier: Send + Sync {
    fn on_captured(&self, outcome: &PersistOutcome);
    fn on_error(&self, err: &AppError);
}

pub trait PeerPusher: Send + Sync {
    fn push_auto(&self, clip: &ClipItem) -> Result<(), AppError>;
}

/// 编排一次剪贴板捕获：
/// 1. 命中写入抑制标记直接跳过；
/// 2. 落库失败仅通知错误，不推送对端；
/// 3. 落库成功先通知本地 UI，再仅当 `inserted && !is_append_session` 时推送对端；
/// 4. 对端推送失败不影响本地历史已落库的事实。
pub fn orchestrate_capture(
    item: CapturedClipboardItem,
    change_id: Option<u64>,
    marker: &ClipboardWriteMarker,
    is_append_session: bool,
    sink: &dyn CaptureSink,
    notifier: &dyn CaptureNotifier,
    pusher: Option<&dyn PeerPusher>,
) -> Option<PersistOutcome> {
    if marker.should_suppress(&item.content_hash, change_id) {
        return None;
    }

    match persist_and_notify(item, is_append_session, sink, notifier, pusher) {
        Ok(outcome) => Some(outcome),
        Err(err) => {
            notifier.on_error(&err);
            None
        }
    }
}

/// Called after platform write suppression. Let the caller retry transient storage
/// errors without notifying the UI for every attempt. A failed push is non-fatal.
pub fn persist_and_notify(
    item: CapturedClipboardItem,
    is_append_session: bool,
    sink: &dyn CaptureSink,
    notifier: &dyn CaptureNotifier,
    pusher: Option<&dyn PeerPusher>,
) -> Result<PersistOutcome, AppError> {
    let outcome = sink.persist(item)?;
    notifier.on_captured(&outcome);
    if outcome.inserted && !is_append_session {
        if let Some(pusher) = pusher {
            if let Err(err) = pusher.push_auto(&outcome.clip) {
                notifier.on_error(&err);
            }
        }
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::util::hash_text;

    struct RecordingSink {
        inserted: bool,
        events: Arc<Mutex<Vec<&'static str>>>,
    }

    impl CaptureSink for RecordingSink {
        fn persist(&self, item: CapturedClipboardItem) -> Result<PersistOutcome, AppError> {
            self.events.lock().unwrap().push("persist");
            Ok(PersistOutcome {
                clip: ClipItem {
                    id: "c1".into(),
                    clip_type: item.clip_type,
                    content_hash: item.content_hash,
                    display_name: item.display_name,
                    preview_text: item.preview_text,
                    text: item.text,
                    source_app: None,
                    last_captured_at: "2026-12-20T00:00:00Z".into(),
                    favorite_count: 0,
                    is_pinned: false,
                },
                total_count: 1,
                inserted: self.inserted,
            })
        }
    }

    struct RecordingNotifier {
        events: Arc<Mutex<Vec<&'static str>>>,
    }

    impl CaptureNotifier for RecordingNotifier {
        fn on_captured(&self, _outcome: &PersistOutcome) {
            self.events.lock().unwrap().push("notify");
        }
        fn on_error(&self, _err: &AppError) {
            self.events.lock().unwrap().push("error");
        }
    }

    struct RecordingPusher {
        events: Arc<Mutex<Vec<&'static str>>>,
        fail: bool,
    }

    impl PeerPusher for RecordingPusher {
        fn push_auto(&self, _clip: &ClipItem) -> Result<(), AppError> {
            self.events.lock().unwrap().push("push");
            if self.fail {
                Err(AppError::internal("peer offline"))
            } else {
                Ok(())
            }
        }
    }

    fn sample_item(text: &str) -> CapturedClipboardItem {
        CapturedClipboardItem {
            clip_type: "text".into(),
            content_hash: hash_text(text),
            preview_text: text.into(),
            text: text.into(),
            image_bytes: None,
            display_name: None,
        }
    }

    #[test]
    fn capture_persists_notifies_then_pushes_only_new_non_append_item() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = RecordingSink {
            inserted: true,
            events: Arc::clone(&events),
        };
        let notifier = RecordingNotifier {
            events: Arc::clone(&events),
        };
        let pusher = RecordingPusher {
            events: Arc::clone(&events),
            fail: false,
        };
        let marker = ClipboardWriteMarker::default();

        let out = orchestrate_capture(
            sample_item("hello"),
            Some(10),
            &marker,
            false,
            &sink,
            &notifier,
            Some(&pusher),
        );
        assert!(out.is_some());
        assert_eq!(*events.lock().unwrap(), vec!["persist", "notify", "push"]);

        // 追加复制会话期间不得自动推送对端
        events.lock().unwrap().clear();
        let _ = orchestrate_capture(
            sample_item("hello2"),
            Some(11),
            &marker,
            true,
            &sink,
            &notifier,
            Some(&pusher),
        );
        assert_eq!(*events.lock().unwrap(), vec!["persist", "notify"]);

        // 去重未新增时不推送对端
        events.lock().unwrap().clear();
        let dup_sink = RecordingSink {
            inserted: false,
            events: Arc::clone(&events),
        };
        let _ = orchestrate_capture(
            sample_item("hello"),
            Some(12),
            &marker,
            false,
            &dup_sink,
            &notifier,
            Some(&pusher),
        );
        assert_eq!(*events.lock().unwrap(), vec!["persist", "notify"]);
    }

    #[test]
    fn clipboard_write_marker_suppresses_recapture() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = RecordingSink {
            inserted: true,
            events: Arc::clone(&events),
        };
        let notifier = RecordingNotifier {
            events: Arc::clone(&events),
        };
        let mut marker = ClipboardWriteMarker::default();
        marker.record(hash_text("self-written"), Some(42));

        let out = orchestrate_capture(
            sample_item("self-written"),
            Some(42),
            &marker,
            false,
            &sink,
            &notifier,
            None,
        );
        assert!(out.is_none());
        assert!(events.lock().unwrap().is_empty());
    }
}
