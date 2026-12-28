//! Clipboard polling runs on its own thread. Only commit the cursor after persistence.
//! A retry keeps the original session so ending append mode can never turn a pending
//! capture into an outgoing automatic push.
use crate::{sync::SyncShared, EventBus};
use ipaste_core::capture::{
    persist_and_notify, CaptureNotifier, CaptureSink, PeerPusher, PersistOutcome,
};
use ipaste_core::error::AppError;
use ipaste_core::events::AppEvent;
use ipaste_core::model::{CapturedClipboardItem, ClipItem};
use ipaste_core::store::Store;
use ipaste_platform::ports::ClipboardPort;

fn notify_failure(events: &EventBus, err: &AppError) {
    events.publish(AppEvent::ErrorRaised {
        request_id: None,
        code: "capture_failed".into(),
        message: err.code().into(),
    });
}

struct Pending {
    change: Option<u64>,
    session: Option<String>,
    attempts: u8,
}

pub(crate) struct Cursor {
    last_change: Option<u64>,
    last_hash: Option<String>,
    pending: Option<Pending>,
    revision: u64,
    needs_baseline: bool,
}

impl Cursor {
    pub fn new(port: &dyn ClipboardPort) -> Self {
        Self {
            last_change: port.current_change_id(),
            last_hash: None,
            pending: None,
            revision: 0,
            needs_baseline: false,
        }
    }

    pub fn poll(
        &mut self,
        port: &dyn ClipboardPort,
        store: &Store,
        events: &EventBus,
        sync: &SyncShared,
        pusher: &dyn PeerPusher,
    ) {
        let state = sync.capture_state();
        if state.revision != self.revision {
            self.revision = state.revision;
            self.pending = None;
            self.last_hash = None;
            self.last_change = state.resume_change;
            self.needs_baseline = state.resume_change.is_none();
        }
        if state.paused {
            return;
        }
        let change = port.current_change_id();
        if self.needs_baseline {
            // No OS sequence number was available at resume. Learn the current
            // value without saving it, retrying a busy clipboard conservatively.
            if let Ok(item) = port.read_current() {
                self.last_hash = item.map(|i| i.content_hash);
                self.last_change = change;
                self.needs_baseline = false;
            }
            return;
        }
        if self.revision != 0 && change.is_none() && self.last_change.is_some() {
            // A transient sequence-number failure cannot certify a post-resume copy.
            return;
        }
        if change.is_some() && self.last_change == change {
            return;
        }
        if self.pending.as_ref().is_none_or(|p| p.change != change) {
            self.pending = Some(Pending {
                change,
                session: sync.session_for_change(change),
                attempts: 0,
            });
        }
        let Some(pending) = self.pending.as_mut() else {
            return;
        };
        pending.attempts += 1;
        let attempt = Capture {
            port,
            store,
            events,
            sync,
            revision: self.revision,
            pending,
        };
        // If the resume baseline lacked an OS sequence, a later sequence alone
        // cannot prove the clipboard changed. Compare the content once too.
        let compare_hash = change.is_none() || (state.awaiting_copy && self.last_change.is_none());
        let previous = if compare_hash {
            self.last_hash.as_deref()
        } else {
            None
        };
        match attempt.read_and_store(previous, pusher) {
            Ok(hash) => self.last_hash = hash,
            Err(AppError::ClipboardBusy | AppError::Store(_)) if pending.attempts < 4 => return,
            Err(err) => notify_failure(events, &err),
        }
        self.last_change = change;
        self.pending = None;
    }
}

struct Capture<'a> {
    port: &'a dyn ClipboardPort,
    store: &'a Store,
    events: &'a EventBus,
    sync: &'a SyncShared,
    pending: &'a Pending,
    revision: u64,
}

impl Capture<'_> {
    fn read_and_store(
        &self,
        last_hash: Option<&str>,
        pusher: &dyn PeerPusher,
    ) -> Result<Option<String>, AppError> {
        let change = self.pending.change;
        if self.port.is_self_write(change, None) {
            return Ok(None);
        }
        let Some(item) = self.port.read_current()? else {
            return Ok(None);
        };
        let hash = item.content_hash.clone();
        if self.sync.capture_state().revision != self.revision
            || self.port.current_change_id() != change
            || self.port.is_self_write(change, Some(&hash))
            || last_hash == Some(&hash)
        {
            return Ok(Some(hash));
        }
        if self.revision != 0 {
            self.sync.confirm_new_copy(self.revision);
        }
        persist_and_notify(
            item,
            self.pending.session.is_some(),
            self,
            self,
            Some(pusher),
        )?;
        Ok(Some(hash))
    }
}

impl CaptureSink for Capture<'_> {
    fn persist(&self, item: CapturedClipboardItem) -> Result<PersistOutcome, AppError> {
        let session = self.pending.session.as_deref();
        let (clip, total_count, inserted) = match session {
            Some(id) if item.clip_type != "image" && !item.text.trim().is_empty() => {
                let snapshot = self
                    .sync
                    .append_copy
                    .lock()
                    .map_err(|_| AppError::internal("追加复制状态不可用"))?
                    .clone();
                if snapshot.session_id.as_deref() != Some(id) {
                    // Session ended while reading. Save locally without writing back.
                    self.store.insert_captured_item(item)?
                } else {
                    let text = if snapshot.text.is_empty() {
                        item.text.trim().to_string()
                    } else {
                        format!(
                            "{}\n{}",
                            snapshot.text.trim_end_matches(['\r', '\n']),
                            item.text.trim()
                        )
                    };
                    let previous = snapshot
                        .clip_id
                        .as_deref()
                        .map(|clip| (clip, snapshot.text.as_str()));
                    let merged = match self.store.append_text(id, previous, text.clone()) {
                        Ok(merged) => merged,
                        Err(AppError::NotFound(_)) => {
                            // A user deleted or edited the old row during this session.
                            self.sync.end_append_if_current(id);
                            return self.store.insert_captured_item(item).map(
                                |(clip, total_count, inserted)| PersistOutcome {
                                    clip,
                                    total_count,
                                    inserted,
                                },
                            );
                        }
                        Err(e) => return Err(e),
                    };
                    let current = {
                        let mut state = self
                            .sync
                            .append_copy
                            .lock()
                            .map_err(|_| AppError::internal("追加复制状态不可用"))?;
                        let current = state.session_id.as_deref() == Some(id);
                        if current {
                            state.clip_id = Some(merged.0.id.clone());
                            state.text = text.clone();
                        }
                        current
                    };
                    if current
                        && self.pending.change == self.port.current_change_id()
                        && self.sync.capture_state().revision == self.revision
                    {
                        if let Err(err) = self.port.write_text(&text) {
                            // Persistence already succeeded. Retrying this input would append it twice.
                            notify_failure(self.events, &err);
                        }
                    }
                    merged
                }
            }
            _ => self.store.insert_captured_item(item)?,
        };
        Ok(PersistOutcome {
            clip,
            total_count,
            inserted,
        })
    }
}

impl CaptureNotifier for Capture<'_> {
    fn on_captured(&self, outcome: &PersistOutcome) {
        self.events.publish(AppEvent::ClipboardCaptured {
            clip: outcome.clip.clone(),
            total_count: outcome.total_count,
        });
    }
    fn on_error(&self, err: &AppError) {
        notify_failure(self.events, err);
    }
}

impl PeerPusher for SyncShared {
    fn push_auto(&self, clip: &ClipItem) -> Result<(), AppError> {
        self.fan_out(clip.clone());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ipaste_core::{credentials::InMemoryCredentialStore, store::StorePaths, util::hash_text};
    use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Device {
        change: AtomicU64,
        no_sequence: bool,
        busy: AtomicU64,
        text: Mutex<String>,
        sent: Mutex<Vec<String>>,
    }
    impl ClipboardPort for Device {
        fn current_change_id(&self) -> Option<u64> {
            (!self.no_sequence).then(|| self.change.load(SeqCst))
        }
        fn read_current(&self) -> Result<Option<CapturedClipboardItem>, AppError> {
            if self
                .busy
                .fetch_update(SeqCst, SeqCst, |n| n.checked_sub(1))
                .is_ok()
            {
                return Err(AppError::ClipboardBusy);
            }
            let text = self.text.lock().unwrap().clone();
            Ok(Some(CapturedClipboardItem {
                clip_type: "text".into(),
                content_hash: hash_text(&text),
                preview_text: text.clone(),
                text,
                display_name: None,
                image_bytes: None,
            }))
        }
        fn write_text(&self, text: &str) -> Result<Option<u64>, AppError> {
            *self.text.lock().unwrap() = text.into();
            self.change.fetch_add(1, SeqCst);
            Ok(self.current_change_id())
        }
    }
    impl PeerPusher for Device {
        fn push_auto(&self, clip: &ClipItem) -> Result<(), AppError> {
            self.sent.lock().unwrap().push(clip.text.clone());
            Ok(())
        }
    }
    #[test]
    fn peer_requests_wait_for_a_fresh_copy_after_resume() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(
            StorePaths::new(dir.path().join("demo.sqlite"), dir.path().join("images")),
            Arc::new(InMemoryCredentialStore::new()),
        )
        .unwrap();
        let events = EventBus::new(16);
        for no_sequence in [false, true] {
            let device = Arc::new(Device {
                no_sequence,
                ..Device::default()
            });
            let sync = SyncShared::with_test_clipboard(device.clone());
            let peer = sync.lan_clipboard(device.clone());
            let mut cursor = Cursor::new(&*device);
            let mut poll = || cursor.poll(&*device, &store, &events, &sync, &*device);
            sync.set_capture_paused(true);
            device.write_text("private").unwrap();
            assert!(peer.read_current().unwrap().is_none());
            sync.set_capture_paused(false);
            let revision = sync.capture_state().revision;
            assert!(peer.read_current().unwrap().is_none());
            poll();
            poll();
            assert!(peer.read_current().unwrap().is_none());
            device.write_text("public").unwrap();
            poll();
            assert!(matches!(peer.read_current().unwrap(),
                Some((_, ipaste_sync::lan::ClipboardContent::Text(text))) if text == "public"));
            sync.set_capture_paused(true);
            device.write_text("private again").unwrap();
            sync.set_capture_paused(false);
            sync.confirm_new_copy(revision);
            assert!(peer.read_current().unwrap().is_none());
        }
    }

    #[test]
    fn resume_without_sequence_number_never_records_the_first_read() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(
            StorePaths::new(dir.path().join("demo.sqlite"), dir.path().join("images")),
            Arc::new(InMemoryCredentialStore::new()),
        )
        .unwrap();
        let device = Arc::new(Device {
            no_sequence: true,
            ..Device::default()
        });
        let sync = SyncShared::with_test_clipboard(device.clone());
        let events = EventBus::new(16);
        let mut cursor = Cursor::new(&*device);
        let mut poll = || cursor.poll(&*device, &store, &events, &sync, &*device);
        sync.set_capture_paused(true);
        device.write_text("private").unwrap();
        sync.set_capture_paused(false);
        device.busy.store(1, SeqCst);
        poll();
        poll();
        poll();
        assert!(store.snapshot().unwrap().page.clips.is_empty());
        device.write_text("new").unwrap();
        poll();
        assert_eq!(device.sent.lock().unwrap().as_slice(), ["new"]);
    }

    #[test]
    fn pause_cancels_retries_and_skips_private_changes_even_between_two_polls() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(
            StorePaths::new(dir.path().join("demo.sqlite"), dir.path().join("images")),
            Arc::new(InMemoryCredentialStore::new()),
        )
        .unwrap();
        let device = Arc::new(Device::default());
        let sync = SyncShared::with_test_clipboard(device.clone());
        let events = EventBus::new(16);
        let mut cursor = Cursor::new(&*device);
        let mut poll = || cursor.poll(&*device, &store, &events, &sync, &*device);
        sync.set_append_copy(true);
        device.write_text("pending").unwrap();
        device.busy.store(2, SeqCst);
        poll();
        sync.set_capture_paused(true);
        sync.set_append_copy(true);
        assert!(!sync.append_enabled());
        device.write_text("private").unwrap();
        poll();
        assert_eq!(device.busy.load(SeqCst), 1, "paused worker must not read");
        sync.set_capture_paused(false);
        poll();
        device.busy.store(0, SeqCst);
        sync.set_capture_paused(true);
        device.write_text("private between polls").unwrap();
        sync.set_capture_paused(false);
        poll();
        assert!(events.drain().is_empty());
        assert!(store.snapshot().unwrap().page.clips.is_empty());
        sync.set_capture_paused(true);
        sync.set_capture_paused(false);
        device.write_text("public after resume").unwrap();
        poll();
        assert_eq!(store.snapshot().unwrap().page.total_count, 1);
        assert_eq!(
            device.sent.lock().unwrap().as_slice(),
            ["public after resume"]
        );
    }

    #[test]
    fn closing_append_before_the_next_poll_does_not_leak_the_last_copy() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(
            StorePaths::new(dir.path().join("demo.sqlite"), dir.path().join("images")),
            Arc::new(InMemoryCredentialStore::new()),
        )
        .unwrap();
        let device = Arc::new(Device::default());
        let sync = SyncShared::with_test_clipboard(device.clone());
        let events = EventBus::new(16);
        let mut cursor = Cursor::new(&*device);
        let mut poll = || cursor.poll(&*device, &store, &events, &sync, &*device);
        sync.set_append_copy(true);
        device.write_text("end").unwrap();
        sync.set_append_copy(false);
        poll();
        sync.set_append_copy(true);
        device.write_text("expire").unwrap();
        sync.expire_append(std::time::Duration::ZERO);
        poll();
        device.write_text("normal").unwrap();
        poll();
        assert_eq!(store.snapshot().unwrap().page.total_count, 3);
        assert_eq!(device.sent.lock().unwrap().as_slice(), ["normal"]);
    }

    #[test]
    fn failed_writes_retry_without_duplicate_push_or_notification() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(
            StorePaths::new(dir.path().join("demo.sqlite"), dir.path().join("images")),
            Arc::new(InMemoryCredentialStore::new()),
        )
        .unwrap();
        let db = store.connect().unwrap();
        let fail = "CREATE TRIGGER fail_insert BEFORE INSERT ON clips BEGIN SELECT RAISE(ABORT, 'busy'); END";
        db.execute_batch(fail).unwrap();
        let events = EventBus::new(16);
        let device = Device::default();
        let mut cursor = Cursor::new(&device);
        let sync = SyncShared::inactive();
        let mut poll = || cursor.poll(&device, &store, &events, &sync, &device);
        device.write_text("retry").unwrap();
        poll();
        assert!(events.drain().is_empty());
        assert!(device.sent.lock().unwrap().is_empty());
        db.execute_batch("DROP TRIGGER fail_insert").unwrap();
        poll();
        poll();
        assert_eq!(events.drain().len(), 1);
        db.execute_batch(fail).unwrap();
        device.write_text("failed").unwrap();
        for _ in 0..6 {
            poll();
        }
        assert!(
            matches!(events.drain().as_slice(), [AppEvent::ErrorRaised{code, ..}] if code=="capture_failed")
        );
        assert_eq!(device.sent.lock().unwrap().as_slice(), ["retry"]);
        assert_eq!(store.snapshot().unwrap().page.total_count, 1);
    }

    #[test]
    fn append_merges_without_sending_and_busy_reads_are_retried() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(
            StorePaths::new(dir.path().join("demo.sqlite"), dir.path().join("images")),
            Arc::new(InMemoryCredentialStore::new()),
        )
        .unwrap();
        let events = EventBus::new(16);
        let device = Device::default();
        let mut cursor = Cursor::new(&device);
        let sync = SyncShared::inactive();
        sync.set_append_copy(true);
        let mut poll = || cursor.poll(&device, &store, &events, &sync, &device);
        for s in ["A", "B", "C"] {
            device.write_text(s).unwrap();
            poll();
        }
        assert_eq!(*device.text.lock().unwrap(), "A\nB\nC");
        let page = store.snapshot().unwrap().page;
        assert_eq!(page.total_count, 1);
        assert_eq!(page.clips[0].text, "A\nB\nC");
        device.write_text("private").unwrap();
        device.busy.store(2, SeqCst);
        poll();
        sync.expire_append(std::time::Duration::ZERO);
        assert!(!sync.append_enabled());
        poll();
        poll();
        assert!(device.sent.lock().unwrap().is_empty());
        assert_eq!(store.snapshot().unwrap().page.total_count, 2);
        for s in ["normal", "other", "normal"] {
            device.write_text(s).unwrap();
            poll();
        }
        assert_eq!(device.sent.lock().unwrap().as_slice(), ["normal", "other"]);
        assert_eq!(events.drain().len(), 7);
    }
}
