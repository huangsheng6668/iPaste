//! 跨设备同步在原生应用里的运行时接线：
//! - 一个专用的 tokio 运行时承载同步传输层（端点、发现、各设备连接）；
//! - 同步事件先进队列，由主线程泵取出后再开窗或刷新列表；
//! - 启动失败不影响应用其余功能，只是同步不可用。
//!
//! 关闭顺序由 `AppContext::shutdown` 保证：同步必须先于 Store 停止，
//! 因为传输层的后台任务仍在读写数据库。

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ipaste_core::credentials::CredentialStore;
use ipaste_core::error::AppError;
use ipaste_core::model::{AppendCopyState, DeviceInfo};
use ipaste_core::store::Store;
use ipaste_platform::ports::ClipboardPort;
use ipaste_sync::lan::events::{
    EVENT_DEVICE_CATEGORY_RECEIVED, EVENT_DEVICE_CLIP_RECEIVED, EVENT_DEVICE_CONTENT_CHANGED,
    EVENT_PAIR_INVITE_STATE, EVENT_PAIR_JOIN_FAILED, EVENT_PAIR_REQUEST,
};
use ipaste_sync::lan::{
    identity, DeviceLinkRegistry, LanClipboard, LanEventSink, NearbyDevice, PairInviteState,
    PairRequested,
};

use crate::services::UiTask;

/// 一次同步状态快照。
#[derive(Debug, Clone, Default)]
pub struct LanState {
    pub running: bool,
    pub devices: Vec<DeviceInfo>,
    pub nearby: Vec<NearbyDevice>,
    pub pending: Option<PairRequested>,
    pub invite: Option<InviteView>,
    pub join_error: Option<String>,
    pub joining: bool,
    pub auto_push_on: bool,
    /// 界面是否使用中文（与设置里的语言一致）。
    pub zh: bool,
}

/// 主线程泵每次取事件得到的、需要立刻响应的事项。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncNotices {
    /// 有新的配对请求等待本机审批，应打开同步窗口。
    pub pair_requested: bool,
    /// 远端内容已写入本地，主面板列表需要刷新。
    pub content_received: bool,
}

/// 本机当前邀请。票据秘密不出传输层，这里只有界面展示与复制所需的字段。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InviteView {
    pub ticket: String,
    pub pin: String,
    pub fingerprint: String,
    /// 邀请过期的 epoch 毫秒。
    pub expires_at: u64,
}

fn unavailable() -> AppError {
    AppError::internal("设备同步未启动")
}

/// 系统剪贴板的同步适配。
struct PlatformLanClipboard {
    clipboard: Arc<dyn ClipboardPort>,
    capture: Arc<Mutex<CaptureState>>,
}

impl LanClipboard for PlatformLanClipboard {
    /// 只用于回应已配对设备的「索取当前剪贴板」。
    fn read_current(&self) -> Result<Option<(String, ipaste_sync::lan::ClipboardContent)>, String> {
        let state = *self.capture.lock().unwrap_or_else(|e| e.into_inner());
        // A paired peer must not retrieve content left on the clipboard during a pause.
        if state.paused || state.awaiting_copy {
            return Ok(None);
        }
        let Some(item) = self.clipboard.read_current().map_err(|e| e.to_string())? else {
            return Ok(None);
        };
        if self
            .capture
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .revision
            != state.revision
        {
            return Ok(None);
        }
        let content = match item.image_bytes {
            Some(png) => ipaste_sync::lan::ClipboardContent::Png(png),
            None => ipaste_sync::lan::ClipboardContent::Text(item.text),
        };
        Ok(Some((item.clip_type, content)))
    }

    fn write_text(&self, text: &str) -> Result<(), String> {
        self.clipboard
            .write_text(text)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    fn write_image(&self, png_path: &str) -> Result<(), String> {
        self.clipboard
            .write_image_file(png_path)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

/// 同步事件出口：事件进队列，等主线程泵来取。
struct QueuedSink {
    queue: Arc<Mutex<Vec<(&'static str, serde_json::Value)>>>,
    wakeup: Arc<tokio::sync::Notify>,
}

impl QueuedSink {
    fn push(&self, name: &'static str, payload: serde_json::Value) {
        let Ok(mut queue) = self.queue.lock() else {
            return;
        };
        // 这三类是「最新状态」而不是增量：覆盖同类旧值即可，不会丢失信息，
        // 也不会因为队列堆积而把关键通知挤掉。
        if REPLACES_SAME.contains(&name) {
            queue.retain(|(n, _)| *n != name);
        }
        queue.push((name, payload));
        while queue.len() > 64 {
            let drop_at = queue
                .iter()
                .position(|(n, _)| !REPLACES_SAME.contains(n))
                .unwrap_or(0);
            queue.remove(drop_at);
        }
        drop(queue);
        self.wakeup.notify_one();
    }
}

impl LanEventSink for QueuedSink {
    fn emit(&self, event: &str, payload: &serde_json::Value) {
        // 只保留界面会响应的事件；其余（设备状态、发送计数）直接忽略。
        if let Some(name) = INTERESTING_EVENTS.iter().find(|n| **n == event) {
            self.push(name, payload.clone());
        }
    }
}

const REPLACES_SAME: &[&str] = &[
    EVENT_PAIR_REQUEST,
    EVENT_PAIR_INVITE_STATE,
    EVENT_PAIR_JOIN_FAILED,
];

const INTERESTING_EVENTS: &[&str] = &[
    EVENT_PAIR_REQUEST,
    EVENT_PAIR_INVITE_STATE,
    EVENT_PAIR_JOIN_FAILED,
    EVENT_DEVICE_CONTENT_CHANGED,
    EVENT_DEVICE_CLIP_RECEIVED,
    EVENT_DEVICE_CATEGORY_RECEIVED,
];

fn invite_view(payload: &serde_json::Value) -> Option<InviteView> {
    let state: PairInviteState = serde_json::from_value(payload.clone()).ok()?;
    let (ticket, pin, fingerprint) = (state.ticket?, state.pin?, state.fingerprint?);
    Some(InviteView {
        ticket,
        pin,
        fingerprint,
        expires_at: state.expires_at.unwrap_or(0),
    })
}

/// 同步在应用范围内共享的状态：运行时句柄、事件队列、追加复制状态。
/// 同步未启动（预览模式、启动失败）时 `registry` 为 `None`，所有操作安全降级。
/// 待推送队列上限：超出说明对端长时间无响应，新内容直接丢弃。
const OUTBOX_CAP: usize = 64;

pub struct SyncShared {
    /// 运行时的轻量句柄。真正的 `Runtime` 由 `SyncOwner` 独占：它不能在异步上下文里释放，
    /// 所以绝不能让后台任务有机会成为释放它的那一方。
    runtime: Option<tokio::runtime::Handle>,
    registry: Mutex<Option<Arc<DeviceLinkRegistry>>>,
    queue: Arc<Mutex<Vec<(&'static str, serde_json::Value)>>>,
    wakeup: Arc<tokio::sync::Notify>,
    pub(crate) append_copy: Arc<Mutex<AppendCopyState>>,
    append_timing: Mutex<AppendTiming>,
    capture: Arc<Mutex<CaptureState>>,
    clipboard: Option<Arc<dyn ClipboardPort>>,
    latest: Mutex<Latest>,
    /// shutdown 已执行：之后才就绪的注册表不能留成「运行中」。
    stopped: AtomicBool,
    /// Keep duplicate submissions out even if the user reopens the device window.
    join_slot: Arc<tokio::sync::Semaphore>,
    /// 待推送的条目，按捕获顺序由一个任务逐条发送。
    outbox: tokio::sync::mpsc::Sender<ipaste_core::model::ClipItem>,
}

/// Every transition invalidates pending reads, even if both clicks fall in one poll.
#[derive(Clone, Copy, Default)]
pub(crate) struct CaptureState {
    pub paused: bool,
    pub revision: u64,
    pub resume_change: Option<u64>,
    pub awaiting_copy: bool,
}

#[derive(Default)]
struct AppendTiming {
    started: Option<std::time::Instant>,
    // Last OS revision at the session boundary, even if the poller hasn't read it yet.
    ended: Option<(Option<u64>, String)>,
}

impl SyncShared {
    /// 未启动同步的句柄（预览模式）：所有操作返回「设备同步未启动」。
    pub fn inactive() -> Self {
        Self::empty()
    }

    #[cfg(test)]
    pub(crate) fn with_test_clipboard(clipboard: Arc<dyn ClipboardPort>) -> Self {
        Self {
            clipboard: Some(clipboard),
            ..Self::empty()
        }
    }

    fn empty() -> Self {
        Self {
            runtime: None,
            registry: Mutex::new(None),
            queue: Arc::new(Mutex::new(Vec::new())),
            wakeup: Arc::default(),
            append_copy: Arc::new(Mutex::new(AppendCopyState::default())),
            append_timing: Mutex::new(AppendTiming::default()),
            capture: Arc::default(),
            clipboard: None,
            latest: Mutex::new(Latest::default()),
            stopped: AtomicBool::new(false),
            join_slot: Arc::new(tokio::sync::Semaphore::new(1)),
            outbox: tokio::sync::mpsc::channel(OUTBOX_CAP).0,
        }
    }

    pub fn is_running(&self) -> bool {
        self.registry.lock().map(|g| g.is_some()).unwrap_or(false)
    }

    /// 登记就绪的注册表。如果 shutdown 刚抢在前面取走了空位，这份迟到的注册表
    /// 没人会再停它，必须就地停掉。
    fn register(&self, registry: Arc<DeviceLinkRegistry>) {
        if let Ok(mut slot) = self.registry.lock() {
            *slot = Some(Arc::clone(&registry));
        }
        if self.stopped.load(Ordering::SeqCst) {
            if let Some(late) = self.registry.lock().ok().and_then(|mut g| g.take()) {
                late.shutdown();
            }
        }
    }

    /// 把刚捕获的条目推送给已配对且在线的设备。同步未就绪时静默跳过。
    pub fn fan_out(&self, clip: ipaste_core::model::ClipItem) {
        // 队列满说明对端卡住了：丢掉这一条，绝不阻塞剪贴板轮询。
        let _ = self.outbox.try_send(clip);
    }

    /// 在同步运行时上执行一个异步操作，结果回填到 `UiTask`。
    fn spawn<T, F, Fut>(&self, job: F) -> UiTask<T>
    where
        T: Send + 'static,
        F: FnOnce(Arc<DeviceLinkRegistry>) -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, String>> + Send + 'static,
    {
        let ready = self.registry.lock().ok().and_then(|g| g.clone());
        let Some(registry) = ready else {
            return UiTask::failed(unavailable());
        };
        let runtime = self.runtime.clone();
        let Some(runtime) = runtime else {
            return UiTask::failed(unavailable());
        };
        UiTask::spawn_on(&runtime, move || job(registry))
    }
}

/// 主线程泵和同步窗口之间共享的「最新状态」。
#[derive(Default)]
struct Latest {
    invite: Option<InviteView>,
    join_error: Option<String>,
}

impl SyncShared {
    /// 取走已排队的同步事件并归类，同时更新邀请与加入失败原因的最新状态。
    pub fn drain(&self) -> SyncNotices {
        let pending = self
            .queue
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        let mut notices = SyncNotices::default();
        for (name, payload) in pending {
            match name {
                EVENT_PAIR_REQUEST => notices.pair_requested = true,
                EVENT_DEVICE_CONTENT_CHANGED
                | EVENT_DEVICE_CLIP_RECEIVED
                | EVENT_DEVICE_CATEGORY_RECEIVED => notices.content_received = true,
                EVENT_PAIR_INVITE_STATE => {
                    let invite = invite_view(&payload);
                    self.latest.lock().unwrap_or_else(|e| e.into_inner()).invite = invite;
                }
                EVENT_PAIR_JOIN_FAILED => {
                    let reason = payload
                        .get("reason")
                        .and_then(|v| v.as_str())
                        .unwrap_or("加入失败")
                        .to_string();
                    self.latest
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .join_error = Some(reason);
                }
                _ => {}
            }
        }
        notices
    }

    /// 当前状态快照。同步未启动时只有 `running` 为 false。
    pub(crate) fn state(&self, store: &Store) -> LanState {
        let mut state = self
            .latest
            .lock()
            .map(|l| LanState {
                invite: l.invite.clone(),
                join_error: l.join_error.clone(),
                ..LanState::default()
            })
            .unwrap_or_default();
        // 锁外再调用注册表：其中的数据库读取可能等锁，不能让剪贴板轮询线程的 fan_out 跟着等。
        let registry = self.registry.lock().ok().and_then(|g| g.clone());
        state.running = registry.is_some();
        state.joining = self.joining();
        if let Some(registry) = registry {
            state.devices = registry.device_infos();
            state.nearby = registry.nearby_devices();
            state.pending = registry.pending_pair_info();
        }
        if let Ok(settings) = store.auto_push_settings() {
            state.auto_push_on = settings.master;
        }
        state.zh = store
            .settings()
            .map(|settings| {
                matches!(
                    settings.language,
                    ipaste_core::model::Language::System | ipaste_core::model::Language::ZhCn
                )
            })
            .unwrap_or(true);
        state
    }

    /// 用户看过加入失败的提示后清除。
    pub fn clear_join_error(&self) {
        if let Ok(mut latest) = self.latest.lock() {
            latest.join_error = None;
        }
    }

    pub(crate) fn capture_state(&self) -> CaptureState {
        *self.capture.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn lan_clipboard(&self, clipboard: Arc<dyn ClipboardPort>) -> Arc<dyn LanClipboard> {
        Arc::new(PlatformLanClipboard {
            clipboard,
            capture: Arc::clone(&self.capture),
        })
    }

    pub(crate) fn confirm_new_copy(&self, revision: u64) {
        let mut state = self.capture.lock().unwrap_or_else(|e| e.into_inner());
        if state.revision == revision && !state.paused {
            state.awaiting_copy = false;
        }
    }

    pub fn capture_paused(&self) -> bool {
        self.capture_state().paused
    }

    pub fn set_capture_paused(&self, paused: bool) {
        let mut state = self.capture.lock().unwrap_or_else(|e| e.into_inner());
        if state.paused == paused {
            return;
        }
        state.paused = paused;
        state.revision = state.revision.wrapping_add(1);
        if paused {
            self.change_append(false, |_, _| true);
        } else {
            state.resume_change = self.clipboard.as_ref().and_then(|p| p.current_change_id());
            state.awaiting_copy = true;
        }
        drop(state);
        self.wakeup.notify_one();
    }

    /// 主面板切换追加复制时调用：追加进行中，收到的内容只入库、不写系统剪贴板。
    pub fn set_append_copy(&self, enabled: bool) {
        let capture = self.capture.lock().unwrap_or_else(|e| e.into_inner());
        if !enabled || !capture.paused {
            self.change_append(enabled, |_, _| true);
        }
    }

    fn change_append(
        &self,
        enabled: bool,
        when: impl FnOnce(&AppendCopyState, &AppendTiming) -> bool,
    ) {
        let mut timing = self.append_timing.lock().unwrap_or_else(|e| e.into_inner());
        let mut state = self.append_copy.lock().unwrap_or_else(|e| e.into_inner());
        if state.is_enabled == enabled || !when(&state, &timing) {
            return;
        }
        if !enabled {
            if let (Some(port), Some(session)) = (&self.clipboard, state.session_id.take()) {
                timing.ended = Some((port.current_change_id(), session));
            }
        }
        *state = AppendCopyState {
            is_enabled: enabled,
            session_id: enabled.then(ipaste_core::util::new_id),
            ..Default::default()
        };
        timing.started = enabled.then(std::time::Instant::now);
        drop(state);
        drop(timing);
        self.wakeup.notify_one();
    }

    pub(crate) fn session_for_change(&self, change: Option<u64>) -> Option<String> {
        let mut timing = self.append_timing.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((last, session)) = timing.ended.take() {
            if last == change || last.is_none() {
                return Some(session);
            }
        }
        self.append_copy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .session_id
            .clone()
    }

    pub(crate) fn end_append_if_current(&self, id: &str) {
        self.change_append(false, |state, _| state.session_id.as_deref() == Some(id));
    }

    pub fn append_enabled(&self) -> bool {
        self.append_copy.lock().is_ok_and(|s| s.is_enabled)
    }

    pub(crate) fn expire_append(&self, timeout: Duration) {
        self.change_append(false, |_, timing| {
            timing.started.is_some_and(|t| t.elapsed() >= timeout)
        });
    }
}

impl SyncShared {
    pub fn send_item(
        &self,
        node: String,
        item: ipaste_sync::lan::registry::ManualClip,
    ) -> UiTask<()> {
        let Some(registry) = self
            .registry
            .lock()
            .ok()
            .and_then(|registry| registry.clone())
        else {
            return UiTask::failed(unavailable());
        };
        UiTask::spawn_blocking(move || registry.queue_manual(&node, &item))
    }

    pub fn create_invite(&self) -> UiTask<()> {
        self.spawn(|r| async move { r.create_invite().await.map(|_| ()) })
    }

    pub fn cancel_invite(&self) -> UiTask<()> {
        self.spawn(|r| async move { r.cancel_invite() })
    }

    pub fn respond_pair(&self, request_id: String, accept: bool) -> UiTask<()> {
        self.spawn(move |r| async move { r.respond_pair(&request_id, accept) })
    }

    pub(crate) fn joining(&self) -> bool {
        self.join_slot.available_permits() == 0
    }

    fn start_join<F, Fut>(&self, join: F) -> UiTask<()>
    where
        F: FnOnce(Arc<DeviceLinkRegistry>) -> Fut + Send + 'static,
        Fut: Future<Output = Result<(), String>> + Send + 'static,
    {
        let Ok(permit) = self.join_slot.clone().try_acquire_owned() else {
            return UiTask::failed(AppError::internal("正在等待配对结果"));
        };
        self.spawn(move |registry| async move {
            let result = join(registry).await;
            drop(permit);
            result
        })
    }

    pub fn join_ticket(&self, ticket: String) -> UiTask<()> {
        self.start_join(move |r| async move { r.join(&ticket).await })
    }

    pub fn join_nearby(&self, endpoint_id: String, pin: String) -> UiTask<()> {
        self.start_join(move |r| async move { r.join_nearby(&endpoint_id, &pin).await })
    }

    pub fn set_send_mode(
        &self,
        node_id: String,
        mode: ipaste_core::model::AutoSyncMode,
    ) -> UiTask<()> {
        self.spawn(move |r| async move {
            r.set_auto_sync(&node_id, mode);
            Ok(())
        })
    }

    pub fn set_recv_mode(
        &self,
        node_id: String,
        mode: ipaste_core::model::AutoSyncMode,
    ) -> UiTask<()> {
        self.spawn(move |r| async move {
            r.set_recv_sync(&node_id, mode);
            Ok(())
        })
    }

    pub fn disconnect_device(&self, node_id: String) -> UiTask<()> {
        self.spawn(move |r| async move {
            r.disconnect(&node_id);
            Ok(())
        })
    }

    pub fn revoke_device(&self, node_id: String) -> UiTask<()> {
        self.spawn(move |r| async move {
            r.revoke(&node_id);
            Ok(())
        })
    }

    pub fn delete_device(&self, node_id: String) -> UiTask<()> {
        self.spawn(move |r| async move {
            r.delete_device(&node_id);
            Ok(())
        })
    }
}

/// 启动同步。返回的句柄由 `AppContext` 持有；调用方必须保证在释放 Store 之前
/// 先调用 [`shutdown`]。
///
/// tokio 运行时在这里同步创建（不联网，很快）；需要联网的端点启动放到运行时上
/// 异步进行，完成前 `is_running()` 为 false，各操作返回「设备同步未启动」。
pub fn start(
    store: Store,
    credentials: Arc<dyn CredentialStore>,
    clipboard: Arc<dyn ClipboardPort>,
    wakeup: Arc<tokio::sync::Notify>,
) -> SyncOwner {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("ipaste-sync")
        .enable_all()
        .build();
    let Ok(runtime) = runtime else {
        eprintln!("[lan-sync] 无法创建同步运行时，设备同步不可用");
        let mut owner = SyncOwner::inactive();
        owner.shared = Arc::new(SyncShared {
            clipboard: Some(clipboard),
            wakeup,
            ..SyncShared::empty()
        });
        return owner;
    };
    // 推送按捕获顺序由一个任务逐条处理：并发推送会让后复制的小图片先到，
    // 先复制的大图片后到并覆盖它。
    let (outbox, mut outbox_rx) =
        tokio::sync::mpsc::channel::<ipaste_core::model::ClipItem>(OUTBOX_CAP);
    let shared = Arc::new(SyncShared {
        runtime: Some(runtime.handle().clone()),
        clipboard: Some(clipboard.clone()),
        wakeup: wakeup.clone(),
        outbox,
        ..SyncShared::empty()
    });
    let queue = Arc::clone(&shared.queue);
    let append_state = Arc::clone(&shared.append_copy);
    let clipboard = shared.lan_clipboard(clipboard);
    {
        let handle = shared.runtime.clone();
        // 处理任务只拿弱引用：它不会让共享状态活过应用退出。
        let target = Arc::downgrade(&shared);
        if let Some(handle) = handle {
            handle.spawn(async move {
                while let Some(clip) = outbox_rx.recv().await {
                    let registry = target
                        .upgrade()
                        .and_then(|t| t.registry.lock().ok().and_then(|g| g.clone()));
                    let Some(registry) = registry else { continue };
                    if let Err(reason) = registry.fan_out_auto(&clip).await {
                        eprintln!("[lan-sync] 自动推送失败：{reason}");
                    }
                }
            });
        }
    }
    // 注册表就绪后写回共享句柄。用弱引用：启动任务不把句柄撑到应用退出之后。
    let ready_registry = {
        let target = Arc::downgrade(&shared);
        move |registry: Arc<DeviceLinkRegistry>| {
            if let Some(target) = target.upgrade() {
                target.register(registry);
            }
        }
    };
    // 只取运行时的轻量句柄：加锁的借用在本语句结束，之后 `shared` 仍可移动。
    let handle = shared.runtime.clone().map(|handle| {
        handle.spawn(async move {
            // 读钥匙串可能一直阻塞（系统弹权限框），所以放进阻塞线程池：
            // 关闭时运行时不必等它，工作线程也不会被占住。
            let prepared = tokio::task::spawn_blocking(move || {
                // store 随结果带回来：阻塞闭包拿走了它的所有权。
                identity::load_or_create_device_secret(&credentials)
                    .map(|secret| (secret, relay_mode(&store), store))
            })
            .await
            .unwrap_or_else(|e| Err(format!("同步启动任务异常结束：{e}")));
            let sink = Arc::new(QueuedSink { queue, wakeup });
            let started = match prepared {
                Ok((secret, relay, store)) => {
                    DeviceLinkRegistry::start(secret, store, sink, relay, append_state, clipboard)
                        .await
                }
                Err(reason) => Err(reason),
            };
            match started {
                Ok(registry) => ready_registry(registry),
                Err(reason) => eprintln!("[lan-sync] 设备同步启动失败：{reason}"),
            }
        })
    });
    if handle.is_none() {
        eprintln!("[lan-sync] 无法提交同步启动任务，设备同步不可用");
    }
    SyncOwner {
        runtime: Some(runtime),
        shared,
    }
}

/// 已保存的中继地址无效或读取失败时回落到默认中继，与旧版一致。
fn relay_mode(store: &Store) -> iroh::RelayMode {
    match store.sync_relay_url() {
        Ok(Some(url)) => match url.parse::<iroh::RelayUrl>() {
            Ok(relay_url) => iroh::RelayMode::Custom(iroh::RelayMap::from_iter([relay_url])),
            Err(error) => {
                eprintln!("[lan-sync] 存储的中继地址无效（{url}），回落默认：{error}");
                iroh::RelayMode::Default
            }
        },
        Ok(None) => iroh::RelayMode::Default,
        Err(reason) => {
            eprintln!("[lan-sync] 读取中继设置失败，回落默认：{reason}");
            iroh::RelayMode::Default
        }
    }
}

/// 同步运行时的所有者，由应用上下文独占。运行时不能在异步上下文里释放，
/// 所以它不放进与后台任务共享的 `SyncShared`。
pub struct SyncOwner {
    runtime: Option<tokio::runtime::Runtime>,
    shared: Arc<SyncShared>,
}

impl SyncOwner {
    /// 未启动同步（预览模式）：所有同步操作返回「设备同步未启动」。
    pub fn inactive() -> Self {
        Self {
            runtime: None,
            shared: Arc::new(SyncShared::empty()),
        }
    }

    pub fn shared(&self) -> Arc<SyncShared> {
        Arc::clone(&self.shared)
    }

    /// 停止同步：先停传输层，再停运行时。必须在释放 Store 之前调用。
    /// 运行时关停有上限时间，避免某个后台任务卡住而拖住应用退出。
    pub fn shutdown(&mut self) {
        self.shared.stopped.store(true, Ordering::SeqCst);
        let registry = self.shared.registry.lock().ok().and_then(|mut g| g.take());
        if let Some(registry) = registry {
            registry.shutdown();
        }
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_timeout(Duration::from_secs(2));
        }
    }
}

/// 应用没有显式关闭就退出时兜底，保证传输层先于数据库停止。
impl Drop for SyncOwner {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn join_slot_blocks_duplicate_submissions_and_recovers_after_error() {
        let shared = SyncShared::inactive();
        let permit = shared.join_slot.clone().try_acquire_owned().unwrap();
        assert!(shared.joining());
        let err = shared.join_ticket(String::new()).recv().unwrap_err();
        assert!(err.to_string().contains("正在等待配对结果"));
        drop(permit);
        assert!(shared
            .join_nearby(String::new(), String::new())
            .recv()
            .is_err());
        assert!(
            !shared.joining(),
            "runtime startup failure must release the slot"
        );
    }

    /// 高频状态事件下，配对请求这类关键通知绝不能被挤掉。
    #[test]
    fn pair_request_survives_an_event_flood() {
        let queue = Arc::new(Mutex::new(Vec::new()));
        let sink = QueuedSink {
            queue: Arc::clone(&queue),
            wakeup: Arc::default(),
        };
        for i in 0..300 {
            sink.emit(
                EVENT_DEVICE_CONTENT_CHANGED,
                &serde_json::json!({ "seq": i }),
            );
        }
        sink.emit(
            EVENT_PAIR_REQUEST,
            &serde_json::json!({ "requestId": "r1", "deviceName": "PC", "fingerprint": "ab12cd34" }),
        );
        for i in 0..300 {
            sink.emit(
                EVENT_DEVICE_CONTENT_CHANGED,
                &serde_json::json!({ "seq": i }),
            );
        }

        let shared = SyncShared::empty();
        {
            // 把同一个队列接到共享状态上，走真实的归类路径。
            let pending = queue.lock().unwrap().clone();
            *shared.queue.lock().unwrap() = pending;
        }
        let notices = shared.drain();
        assert!(
            notices.pair_requested,
            "配对请求必须在 600 条后续事件之后仍然存在"
        );
        assert!(notices.content_received);
    }

    /// 「最新状态」类事件只保留最后一条：邀请状态被覆盖而不是堆积。
    #[test]
    fn latest_state_events_replace_older_ones() {
        let queue = Arc::new(Mutex::new(Vec::new()));
        let sink = QueuedSink {
            queue: Arc::clone(&queue),
            wakeup: Arc::default(),
        };
        let invite = |pin: &str| {
            serde_json::json!({
                "ticket": "ipaste-pair-v1:abc",
                "expiresAt": 1_900_000_000_000_u64,
                "pin": pin,
                "fingerprint": "ab12cd34",
            })
        };
        sink.emit(EVENT_PAIR_INVITE_STATE, &invite("111111"));
        sink.emit(EVENT_PAIR_INVITE_STATE, &invite("222222"));
        sink.emit(
            "ipaste://device-status-changed",
            &serde_json::json!({ "nodeId": "n" }),
        );

        let shared = SyncShared::empty();
        *shared.queue.lock().unwrap() = queue.lock().unwrap().clone();
        shared.drain();
        let invite = shared.latest.lock().unwrap().invite.clone();
        assert_eq!(invite.map(|i| i.pin), Some("222222".to_string()));
    }

    /// 未启动同步的句柄：所有操作安全降级，不 panic。
    #[test]
    fn inactive_shared_degrades_safely() {
        let shared = SyncShared::inactive();
        assert!(!shared.is_running());
        assert_eq!(shared.drain(), SyncNotices::default());
        assert!(shared.create_invite().try_recv().is_some());
    }

    /// 共享句柄被别处多留一份时，释放所有者仍然正常：运行时不在共享句柄里，
    /// 所以不会出现「在异步上下文里释放运行时」的情况。
    #[test]
    fn owner_drops_cleanly_while_shared_handle_outlives_it() {
        let mut owner = SyncOwner::inactive();
        let kept = owner.shared();
        owner.shutdown();
        drop(owner);
        assert!(!kept.is_running());
        // 没有显式 shutdown、直接释放也要安全（Drop 兜底）。
        drop(SyncOwner::inactive());
    }

    /// 剪贴板轮询线程调用 fan_out 时绝不能被阻塞或 panic：队列满了就直接丢弃。
    #[test]
    fn fan_out_never_blocks_or_panics_when_the_queue_is_full() {
        let shared = SyncShared::inactive();
        let clip = ipaste_core::model::ClipItem {
            id: "c1".into(),
            clip_type: "text".into(),
            content_hash: "h".into(),
            display_name: None,
            preview_text: String::new(),
            text: "hello".into(),
            source_app: None,
            last_captured_at: String::new(),
            favorite_count: 0,
            is_pinned: false,
        };
        // 没有消费者：超过容量后每次 try_send 都是「满」，必须静默返回。
        for _ in 0..(OUTBOX_CAP + 50) {
            shared.fan_out(clip.clone());
        }
        assert!(!shared.is_running());
    }

    #[test]
    fn sync_notices_and_capture_transitions_wake_an_idle_panel() {
        use std::{
            future::Future,
            pin::pin,
            task::{Context, Waker},
        };
        let shared = SyncShared::inactive();
        let sink = QueuedSink {
            queue: shared.queue.clone(),
            wakeup: shared.wakeup.clone(),
        };
        let signalled = || {
            pin!(shared.wakeup.notified())
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_ready()
        };
        assert!(!signalled());
        sink.emit(EVENT_PAIR_REQUEST, &serde_json::Value::Null);
        assert!(signalled() && shared.drain().pair_requested);
        shared.set_append_copy(true);
        assert!(signalled() && shared.append_enabled());
        shared.set_capture_paused(true);
        assert!(signalled() && !shared.append_enabled());
        shared.set_capture_paused(true);
        assert!(!signalled());
        shared.set_capture_paused(false);
        assert!(signalled());
    }
}
