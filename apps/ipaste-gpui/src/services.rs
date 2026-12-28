//! 不透明 `UiTask<T>`、类型化 `AppCommands` 与私有 `AppContext::open`（Foundation Task 8）。
//!
//! 设计约束：
//! - 后台工作线程执行所有 SQLite / 剪贴板 / 粘贴调用，绝不在 GPUI 主线程同步阻塞；
//! - 不向 UI 暴露任何 Tokio runtime、线程句柄或明文凭据；
//! - `AppContext::open` 仅对 `bootstrap` 模块可见，强制全部启动经由 `AppBootstrap::start`；
//! - 有序关闭：停止接单 → 注销平台热键/监听 → 回收工作线程 → 释放 Store 与 `SingleInstanceLock`（幂等）。

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::task::{Context as TaskContext, Poll, Waker};
use std::thread::{self, JoinHandle};

use ipaste_core::error::AppError;
use ipaste_core::events::AppEvent;
use ipaste_core::model::{
    AppSettings, CapturedClipboardItem, Category, CategoryItem, ClipItem, ClipPage,
    CloudOcrPromptMessage, CollectionKind, CoreSnapshot, OcrMode, OpenaiOcrProfile, PasteRequest,
    PasteResult, SearchResult, SettingsPatch,
};
use ipaste_core::store::{PanelRead, Store};
use ipaste_core::util::{clean_shortcut_portable, hash_bytes, hash_text};
use ipaste_ocr::installer::source::OcrModelStatus;
use ipaste_ocr::installer::InstalledModel;
use ipaste_ocr::types::{OcrEngineId, OcrLanguage, OcrResult};
use ipaste_platform::capture::LogicalSelection;
use ipaste_platform::instance::SingleInstanceLock;
use ipaste_platform::native_hotkey::shortcuts_conflict;
use ipaste_platform::paths::{AppPaths, DataProfile};
use ipaste_platform::permissions::{PermissionKind, PermissionSnapshot};
use ipaste_platform::ports::PlatformPorts;

use crate::events::EventBus;
use crate::ocr_runtime::{
    cancelled_result, capture_app_error, recognize_with_cloud, OcrShared, ScreenshotBegin,
    ScreenshotCrop,
};

/// 原生入口身份与版本配置（构造自 Phase 0 兼容矩阵）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeAppConfig {
    pub product_name: String,
    pub bundle_id: String,
    pub version: String,
    pub target: String,
    pub minimum_os_version: String,
    pub release_channel: String,
    pub data_profile: DataProfile,
}

impl NativeAppConfig {
    /// Preview 隔离配置：独立 bundle ID、数据目录、凭据命名空间与渠道，关闭自启/监听。
    pub fn preview_isolated(data_root: std::path::PathBuf) -> Self {
        Self {
            product_name: "iPaste Preview".to_string(),
            bundle_id: ipaste_platform::paths::PREVIEW_BUNDLE_ID.to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            target: current_target_label().to_string(),
            minimum_os_version: current_min_os_floor().to_string(),
            release_channel: "preview".to_string(),
            data_profile: DataProfile::Isolated(data_root),
        }
    }

    /// 正式生产配置：复用 `com.ipaste.desktop` 数据目录与 `iPaste` 系统凭据命名空间，开启真实剪贴板与回贴。
    pub fn production() -> Self {
        Self {
            product_name: "iPaste".to_string(),
            bundle_id: ipaste_platform::paths::PRODUCTION_BUNDLE_ID.to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            target: current_target_label().to_string(),
            minimum_os_version: current_min_os_floor().to_string(),
            release_channel: "stable".to_string(),
            data_profile: DataProfile::Production,
        }
    }
}

fn current_target_label() -> &'static str {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        "windows-x86_64"
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "darwin-aarch64"
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        "darwin-x86_64"
    }
    #[cfg(not(any(
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64")
    )))]
    {
        "unknown"
    }
}

fn current_min_os_floor() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "10.0.15063"
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "11.0"
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        "10.15.7"
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        "0.0"
    }
}

struct UiTaskSlot<T> {
    result: Option<Result<T, AppError>>,
    closed: bool,
    waker: Option<Waker>,
}

struct UiTaskSender<T> {
    state: Arc<(Mutex<UiTaskSlot<T>>, Condvar)>,
    sent: bool,
}

impl<T> UiTaskSender<T> {
    fn send(mut self, outcome: Result<T, AppError>) {
        self.sent = true;
        let (lock, cvar) = &*self.state;
        let waker = if let Ok(mut slot) = lock.lock() {
            slot.result = Some(outcome);
            slot.closed = true;
            slot.waker.take()
        } else {
            None
        };
        cvar.notify_all();
        if let Some(w) = waker {
            w.wake();
        }
    }
}

impl<T> Drop for UiTaskSender<T> {
    fn drop(&mut self) {
        if self.sent {
            return;
        }
        let (lock, cvar) = &*self.state;
        let waker = if let Ok(mut slot) = lock.lock() {
            if slot.result.is_none() {
                slot.result = Some(Err(AppError::internal("后台服务已关闭，请求未完成")));
            }
            slot.closed = true;
            slot.waker.take()
        } else {
            None
        };
        cvar.notify_all();
        if let Some(w) = waker {
            w.wake();
        }
    }
}

/// 不透明单次消费任务句柄：同时支持同步 `recv()`、`try_recv()` 与 GPUI 异步 `await`（零新依赖）。
pub struct UiTask<T> {
    state: Arc<(Mutex<UiTaskSlot<T>>, Condvar)>,
}

impl<T> UiTask<T> {
    fn channel() -> (UiTaskSender<T>, Self) {
        let state = Arc::new((
            Mutex::new(UiTaskSlot {
                result: None,
                closed: false,
                waker: None,
            }),
            Condvar::new(),
        ));
        (
            UiTaskSender {
                state: Arc::clone(&state),
                sent: false,
            },
            Self { state },
        )
    }

    pub(crate) fn failed(err: AppError) -> Self {
        let (tx, rx) = Self::channel();
        tx.send(Err(err));
        rx
    }

    /// 在同步运行时上执行一个异步操作，结果回填到任务句柄。供设备同步的命令使用：
    /// 同步代码运行在自己的 tokio 运行时上，而不是核心工作线程。
    pub(crate) fn spawn_on<F, Fut>(runtime: &tokio::runtime::Handle, job: F) -> Self
    where
        T: Send + 'static,
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, String>> + Send + 'static,
    {
        let (tx, rx) = Self::channel();
        runtime.spawn(async move {
            let outcome = job().await.map_err(AppError::internal);
            tx.send(outcome);
        });
        rx
    }

    /// 在独立阻塞线程上执行一个同步任务，结果回填到任务句柄。供 OCR 相关命令使用：
    /// 抓屏、PNG 编码、推理与模型下载既不能占用核心 worker，也不能在 GPUI 主线程运行；
    /// 模型下载器使用阻塞 HTTP 客户端，更不能落在 tokio 运行时线程上。
    pub(crate) fn spawn_blocking<F>(job: F) -> Self
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T, String> + Send + 'static,
    {
        Self::spawn_typed(move || job().map_err(AppError::internal))
    }

    /// [`Self::spawn_blocking`] 的类型化版本：任务直接返回 `AppError`，
    /// 供需要保留错误 `code`（如截图会话错误）的命令使用；线程与回填机制相同。
    pub(crate) fn spawn_typed<F>(job: F) -> Self
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T, AppError> + Send + 'static,
    {
        let (tx, rx) = Self::channel();
        let spawned = thread::Builder::new()
            .name("ipaste-ocr".to_string())
            .spawn(move || {
                tx.send(job());
            });
        if let Err(error) = spawned {
            // 线程未能启动：闭包（含发送端）已被丢弃，这里改为返回明确的失败任务
            return UiTask::failed(AppError::internal(format!(
                "启动 OCR 后台线程失败：{error}"
            )));
        }
        rx
    }

    /// 阻塞等待结果（供后台/测试消费；GPUI 视图应直接 `.await`）。
    pub fn recv(self) -> Result<T, AppError> {
        let (lock, cvar) = &*self.state;
        let mut slot = lock
            .lock()
            .map_err(|_| AppError::internal("任务结果锁中毒"))?;
        while slot.result.is_none() && !slot.closed {
            slot = cvar
                .wait(slot)
                .map_err(|_| AppError::internal("任务等待锁中毒"))?;
        }
        slot.result
            .take()
            .unwrap_or_else(|| Err(AppError::internal("后台服务已关闭，请求未完成")))
    }

    /// 非阻塞轮询结果。
    pub fn try_recv(&self) -> Option<Result<T, AppError>> {
        let (lock, _) = &*self.state;
        let mut slot = lock.lock().ok()?;
        slot.result.take()
    }
}

impl<T> Future for UiTask<T> {
    type Output = Result<T, AppError>;

    fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        let (lock, _) = &*self.state;
        let Ok(mut slot) = lock.lock() else {
            return Poll::Ready(Err(AppError::internal("任务结果锁中毒")));
        };
        if let Some(res) = slot.result.take() {
            return Poll::Ready(res);
        }
        if slot.closed {
            return Poll::Ready(Err(AppError::internal("后台服务已关闭，请求未完成")));
        }
        slot.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

type WorkJob = Box<dyn FnOnce(&Store, &PlatformPorts, &EventBus) + Send + 'static>;

/// 供 UI 持有的类型化命令句柄（不含 Tokio runtime、不含明文凭据句柄）。
#[derive(Clone)]
pub struct AppCommands {
    tx: Arc<Mutex<Option<mpsc::Sender<WorkJob>>>>,
    hotkeys: Arc<dyn ipaste_platform::ports::HotkeyPort>,
    paste: Arc<dyn ipaste_platform::ports::PastePort>,
    clipboard: Arc<dyn ipaste_platform::ports::ClipboardPort>,
    paste_target: Option<Arc<ipaste_platform::native_paste::PasteTarget>>,
    // One runtime can have many short-lived panel views. A worker may outlive
    // the view that submitted its paste, but never a newer panel activation.
    active_panel: Arc<AtomicU64>,
    panel_session: Option<u64>,
    // Shared by panel instances for this runtime only. Never persist queries or clipboard text.
    last_panel_category: Arc<Mutex<Option<String>>>,
    production: bool,
    append_timeout_secs: Arc<AtomicU64>,
    accepting: Arc<AtomicBool>,
    latest_query_request_id: Arc<AtomicU64>,
    /// 设备同步句柄；同步启动后填入，预览模式下始终为空。
    sync: Arc<Mutex<Option<Arc<crate::sync::SyncShared>>>>,
    /// OCR 运行时共享状态：截图会话、模型管理与本地引擎。
    ocr: Arc<OcrShared>,
}

impl AppCommands {
    #[cfg(windows)]
    pub(crate) fn is_production(&self) -> bool {
        self.production
    }

    /// 设备同步句柄（同步未启动时为 `None`）。
    pub fn sync(&self) -> Option<Arc<crate::sync::SyncShared>> {
        self.sync.lock().ok().and_then(|g| g.clone())
    }
    fn dispatch<T, F>(&self, f: F) -> UiTask<T>
    where
        T: Send + 'static,
        F: FnOnce(&Store, &PlatformPorts, &EventBus) -> Result<T, AppError> + Send + 'static,
    {
        if !self.accepting.load(Ordering::SeqCst) {
            return UiTask::failed(AppError::internal("应用正在关闭，不再接收新请求"));
        }
        let guard = match self.tx.lock() {
            Ok(g) => g,
            Err(_) => return UiTask::failed(AppError::internal("命令通道锁中毒")),
        };
        let Some(sender) = guard.as_ref() else {
            return UiTask::failed(AppError::internal("后台工作队列已关闭"));
        };
        let (res_tx, res_rx) = UiTask::channel();
        let job: WorkJob = Box::new(move |store, ports, events| {
            let outcome = f(store, ports, events);
            if let Err(ref err) = outcome {
                events.publish(AppEvent::from_error(None, err));
            }
            res_tx.send(outcome);
        });
        if sender.send(job).is_err() {
            return UiTask::failed(AppError::internal("后台工作队列已关闭"));
        }
        res_rx
    }

    /// 自动同步总开关（只改设置，不需要同步运行时）。
    pub fn set_auto_push(&self, enabled: bool) -> UiTask<ipaste_core::model::AutoPushSettings> {
        self.dispatch(move |store, _ports, _events| {
            let notify = store.auto_push_settings()?.notify;
            store.update_auto_push_settings(enabled, notify)
        })
    }

    /// 读取设备同步的当前状态快照（同步未启动时 `running` 为 false）。
    pub fn lan_state(&self) -> UiTask<crate::sync::LanState> {
        let sync = self.sync();
        self.dispatch(move |store, _ports, _events| {
            Ok(match sync {
                Some(sync) => sync.state(store),
                None => crate::sync::LanState::default(),
            })
        })
    }

    pub fn current_query_request_id(&self) -> u64 {
        self.latest_query_request_id.load(Ordering::SeqCst)
    }

    // All panel queries replace the same list. Skip obsolete jobs in the queue,
    // interrupt long SQLite reads, and suppress their results (including errors).
    fn dispatch_query<T: Send + 'static>(
        &self,
        request_id: u64,
        read: impl FnOnce(&PanelRead<'_>) -> Result<T, AppError> + Send + 'static,
    ) -> UiTask<Option<T>> {
        let latest = Arc::clone(&self.latest_query_request_id);
        latest.fetch_max(request_id, Ordering::SeqCst);
        self.dispatch(move |store, _, _| {
            if request_id != latest.load(Ordering::SeqCst) {
                return Ok(None);
            }
            let active = Arc::clone(&latest);
            let result = store.panel_read().and_then(|reader| {
                reader.cancel_when(move || request_id != active.load(Ordering::Relaxed));
                read(&reader)
            });
            if request_id != latest.load(Ordering::SeqCst) {
                return Ok(None);
            }
            result.map(Some)
        })
    }

    /// None means that this profile has no access to login items.
    pub fn autostart(&self, requested: Option<bool>) -> UiTask<Option<bool>> {
        let supported = self.production && cfg!(any(windows, target_os = "macos"));
        self.dispatch(move |_, _, _| {
            if !supported {
                return Ok(None);
            }
            ipaste_platform::autostart::login_item(requested).map(Some)
        })
    }

    pub fn settings(&self) -> UiTask<AppSettings> {
        self.dispatch(|store, _, _| store.settings())
    }

    pub(crate) fn panel_snapshot(&self) -> UiTask<ipaste_core::store::PanelSnapshot> {
        self.dispatch(|store, _, _| store.panel_snapshot())
    }

    pub fn snapshot(&self) -> UiTask<CoreSnapshot> {
        self.dispatch(|store, _, _| store.snapshot())
    }

    // Return the page only to its requester. Broadcasting a second copy retains
    // entire clip bodies indefinitely in previews that have no event pump.
    pub fn list_history_page(
        &self,
        request_id: u64,
        offset: usize,
        limit: usize,
        search: String,
        type_filter: String,
    ) -> UiTask<Option<ClipPage>> {
        self.dispatch_query(request_id, move |reader| {
            reader.list_clips_page(offset, limit, &search, &type_filter)
        })
    }

    pub fn search_with_fallback(
        &self,
        request_id: u64,
        offset: usize,
        limit: usize,
        search: String,
        type_filter: String,
    ) -> UiTask<Option<SearchResult>> {
        self.dispatch_query(request_id, move |reader| {
            reader.search_with_fallback(offset, limit, &search, &type_filter)
        })
    }

    pub(crate) fn refresh_history(
        &self,
        request_id: u64,
        loaded: usize,
        previous_total: usize,
        search: String,
        type_filter: String,
    ) -> UiTask<Option<SearchResult>> {
        self.dispatch_query(request_id, move |reader| {
            reader.refresh_history(loaded, previous_total, &search, &type_filter)
        })
    }

    pub fn get_item(&self, id: String, collection: CollectionKind) -> UiTask<Option<ClipItem>> {
        self.dispatch(move |store, _, _| store.get_item(&id, collection))
    }

    pub fn update_clip_content(
        &self,
        id: String,
        collection: CollectionKind,
        text: String,
    ) -> UiTask<ClipItem> {
        self.dispatch(move |store, _, events| {
            let item = store.update_clip_content(&id, collection, text)?;
            events.publish(AppEvent::ListRefreshRequested { generation: 0 });
            Ok(item)
        })
    }

    pub fn list_categories(&self) -> UiTask<Vec<Category>> {
        self.dispatch(|store, _, _| store.list_categories())
    }

    pub fn change_category(
        &self,
        change: ipaste_core::store::categories::CategoryChange,
    ) -> UiTask<Vec<Category>> {
        self.dispatch(move |store, _, events| {
            let categories = store.change_category(change)?;
            events.publish(AppEvent::ListRefreshRequested { generation: 0 });
            Ok(categories)
        })
    }

    pub fn list_category_items(&self, category_id: String) -> UiTask<Vec<CategoryItem>> {
        self.dispatch(move |store, _, _| store.list_category_items(&category_id))
    }

    pub fn search_category_items(
        &self,
        request_id: u64,
        category_id: String,
        query: String,
    ) -> UiTask<Option<Vec<CategoryItem>>> {
        let latest = Arc::clone(&self.latest_query_request_id);
        self.dispatch_query(request_id, move |reader| {
            let mut items = reader.list_category_items(&category_id)?;
            let query = crate::search::normalize_query(&query);
            if !query.is_empty() {
                items.retain(|item| {
                    request_id == latest.load(Ordering::Relaxed)
                        && crate::search::matches_normalized(&item.into(), &query)
                });
            }
            Ok(items)
        })
    }

    pub fn save_clip_to_category(
        &self,
        clip_id: String,
        category_id: String,
    ) -> UiTask<CategoryItem> {
        self.dispatch(move |store, _, _| store.save_clip_to_category(&clip_id, &category_id))
    }

    pub fn set_history_pinned(&self, id: String, pinned: bool) -> UiTask<bool> {
        self.dispatch(move |store, _, _| store.set_history_pinned(&id, pinned))
    }

    pub fn set_category_item_pinned(
        &self,
        category_id: String,
        id: String,
        pinned: bool,
    ) -> UiTask<bool> {
        self.dispatch(move |store, _, _| store.set_category_item_pinned(&category_id, &id, pinned))
    }

    pub fn delete_clip(&self, id: String) -> UiTask<bool> {
        self.dispatch(move |store, _, _| store.delete_clip(&id))
    }

    pub fn delete_category_item(&self, category_id: String, id: String) -> UiTask<bool> {
        self.dispatch(move |store, _, _| store.delete_category_item(&category_id, &id))
    }

    pub fn update_settings(&self, patch: SettingsPatch) -> UiTask<AppSettings> {
        let timeout = self.append_timeout_secs.clone();
        self.dispatch(move |store, _, events| {
            let settings = store.apply_settings_patch(patch)?;
            timeout.store(
                settings.append_copy_timeout_minutes as u64 * 60,
                Ordering::Relaxed,
            );
            events.publish(AppEvent::SettingsUpdated {
                settings: settings.clone(),
            });
            Ok(settings)
        })
    }

    /// 独立快捷键更新命令：先校验格式与互斥，再让平台注册新快捷键，失败回滚且不写入 Store。
    pub fn update_main_shortcut(&self, shortcut: String) -> UiTask<AppSettings> {
        self.dispatch(move |store, ports, events| {
            let cleaned = clean_shortcut_portable(shortcut).map_err(AppError::invalid_input)?;
            let current = store.settings()?;
            if shortcuts_conflict(&cleaned, &current.ocr_shortcut) {
                return Err(AppError::invalid_input(
                    "主面板快捷键与截图 OCR 快捷键不能相同",
                ));
            }
            ports.hotkeys.update_main_shortcut(&cleaned)?;
            let settings = match store.update_shortcut(cleaned) {
                Ok(settings) => settings,
                Err(err) => {
                    ports.hotkeys.update_main_shortcut(&current.shortcut)?;
                    return Err(err);
                }
            };
            events.publish(AppEvent::SettingsUpdated {
                settings: settings.clone(),
            });
            Ok(settings)
        })
    }

    pub fn update_ocr_shortcut(&self, shortcut: String) -> UiTask<AppSettings> {
        self.dispatch(move |store, ports, events| {
            let cleaned = clean_shortcut_portable(shortcut).map_err(AppError::invalid_input)?;
            let current = store.settings()?;
            if shortcuts_conflict(&cleaned, &current.shortcut) {
                return Err(AppError::invalid_input(
                    "截图 OCR 快捷键与主面板快捷键不能相同",
                ));
            }
            ports.hotkeys.update_ocr_shortcut(&cleaned)?;
            let settings = match store.update_ocr_shortcut(cleaned) {
                Ok(settings) => settings,
                Err(err) => {
                    ports.hotkeys.update_ocr_shortcut(&current.ocr_shortcut)?;
                    return Err(err);
                }
            };
            events.publish(AppEvent::SettingsUpdated {
                settings: settings.clone(),
            });
            Ok(settings)
        })
    }

    /// 录制快捷键期间临时暂停/恢复全局热键监听，避免按下旧组合键误唤起主面板。
    pub fn set_hotkeys_enabled(&self, enabled: bool) -> UiTask<()> {
        // Pausing must reach the hotkey pump even while a query, paste or a
        // registration awaiting its UI reply is occupying the worker.
        if !self.accepting.load(Ordering::SeqCst) {
            return UiTask::failed(AppError::internal("应用正在关闭，不再接收新请求"));
        }
        let (sender, task) = UiTask::channel();
        sender.send(self.hotkeys.set_enabled(enabled));
        task
    }

    /// 查询系统辅助功能与屏幕录制权限实时状态。
    pub fn permission_snapshot(&self) -> UiTask<PermissionSnapshot> {
        self.dispatch(move |_store, ports, _| Ok(ports.permissions.snapshot()))
    }

    /// 向操作系统发起指定权限授权请求并返回最新权限快照。
    pub fn request_permission(&self, kind: PermissionKind) -> UiTask<PermissionSnapshot> {
        self.dispatch(move |_store, ports, _| {
            let _ = ports.permissions.request(kind)?;
            Ok(ports.permissions.snapshot())
        })
    }

    /// 打开系统对应权限设置页。
    pub fn open_permission_settings(&self, kind: PermissionKind) -> UiTask<()> {
        self.dispatch(move |_store, ports, _| ports.permissions.open_system_settings(kind))
    }

    /// 读取截图和查看器共用的脱敏 OCR 配置与语言偏好。
    pub fn viewer_ocr_settings(&self) -> UiTask<(AppSettings, OcrLanguage)> {
        self.dispatch(|store, _, _| {
            let language = store
                .ocr_language_preference()?
                .as_deref()
                .and_then(OcrLanguage::from_code)
                .unwrap_or(OcrLanguage::Auto);
            Ok((store.settings()?, language))
        })
    }

    pub fn update_ocr_language_preference(&self, lang: String) -> UiTask<String> {
        self.dispatch(move |store, _, _| store.update_ocr_language_preference(&lang))
    }

    /// 新增或更新一个 OpenAI 兼容 OCR 接口（明文密钥仅写入凭据库，返回脱敏设置）。
    pub fn save_openai_ocr_profile(
        &self,
        profile: OpenaiOcrProfile,
        prompts: Option<Vec<CloudOcrPromptMessage>>,
    ) -> UiTask<AppSettings> {
        self.dispatch(move |store, _, events| {
            let settings = store.save_openai_ocr_profile(profile, prompts)?;
            events.publish(AppEvent::SettingsUpdated {
                settings: settings.clone(),
            });
            Ok(settings)
        })
    }

    /// 单独保存 OpenAI 兼容 OCR 共用识别提示词消息列表，返回脱敏设置。
    pub fn save_openai_ocr_prompts(
        &self,
        prompts: Vec<CloudOcrPromptMessage>,
    ) -> UiTask<AppSettings> {
        self.dispatch(move |store, _, events| {
            let settings = store.save_openai_ocr_prompts(prompts)?;
            events.publish(AppEvent::SettingsUpdated {
                settings: settings.clone(),
            });
            Ok(settings)
        })
    }

    pub fn set_openai_ocr_active_profile(&self, profile_id: String) -> UiTask<AppSettings> {
        self.dispatch(move |store, _, events| {
            let settings = store.set_openai_ocr_active_profile(profile_id)?;
            events.publish(AppEvent::SettingsUpdated {
                settings: settings.clone(),
            });
            Ok(settings)
        })
    }

    pub fn delete_openai_ocr_profile(&self, profile_id: String) -> UiTask<AppSettings> {
        self.dispatch(move |store, _, events| {
            let settings = store.delete_openai_ocr_profile(profile_id)?;
            events.publish(AppEvent::SettingsUpdated {
                settings: settings.clone(),
            });
            Ok(settings)
        })
    }

    pub fn clear_openai_ocr_config(&self) -> UiTask<AppSettings> {
        self.dispatch(move |store, _, events| {
            let settings = store.clear_openai_ocr_config()?;
            events.publish(AppEvent::SettingsUpdated {
                settings: settings.clone(),
            });
            Ok(settings)
        })
    }

    pub fn apply_clip(&self, request_id: u64, request: PasteRequest) -> UiTask<PasteResult> {
        let target = self.paste_target.clone();
        let active = self.active_panel.clone();
        let session = self.panel_session;
        let accepting = self.accepting.clone();
        let current = move || {
            accepting.load(Ordering::SeqCst)
                && session.is_none_or(|id| active.load(Ordering::SeqCst) == id)
        };
        // A query, store write or another paste may still be occupying the worker.
        // Sample the OS sequence number only, never clipboard data on the UI thread.
        let submitted = self.clipboard.current_change_id();
        self.dispatch(move |_store, ports, events| {
            let can_write =
                || submitted.is_none() || submitted == ports.clipboard.current_change_id();
            let result = ports
                .paste
                .apply_clip_if_current(&request, target.as_deref(), &can_write, &current)
                .inspect_err(|_| {
                    events.publish(AppEvent::ErrorRaised {
                        request_id: Some(request_id),
                        code: "paste_failed".into(),
                        message: "剪贴板写入失败".into(),
                    });
                })?;
            events.publish(AppEvent::PasteCompleted {
                request_id,
                result: result.clone(),
            });
            Ok(result)
        })
    }

    /// 仅写回系统剪贴板（用于 `Ctrl/Cmd+C` 复制，不模拟目标窗口粘贴）。
    pub fn copy_clip_only(&self, request: PasteRequest) -> UiTask<PasteResult> {
        self.dispatch(move |_store, ports, _| {
            if request.clip_type == "image" {
                ports.clipboard.write_image_file(&request.text)?;
            } else {
                ports.clipboard.write_text(&request.text)?;
            }
            Ok(PasteResult {
                copied_to_clipboard: true,
                pasted_to_target: false,
                fallback_reason: None,
            })
        })
    }

    /// 把 OCR 识别文本复制到系统剪贴板（不模拟目标窗口粘贴）。
    pub fn copy_text(&self, text: String) -> UiTask<PasteResult> {
        self.copy_clip_only(PasteRequest {
            history_id: String::new(),
            clip_type: "text".to_string(),
            text,
        })
    }

    pub(crate) fn clipboard_revision(&self) -> Option<u64> {
        self.clipboard.current_change_id()
    }

    // 只有截图自动复制才需要此限制。手动点击复制始终代表用户最新的意图。
    pub(crate) fn copy_ocr_result_if_current(
        &self,
        text: String,
        revision: Option<u64>,
        cancel: Arc<AtomicBool>,
    ) -> UiTask<bool> {
        let accepting = self.accepting.clone();
        self.dispatch(move |_, ports, _| {
            let request = PasteRequest {
                history_id: String::new(),
                clip_type: "text".into(),
                text,
            };
            let ready = || {
                accepting.load(Ordering::Acquire)
                    && !cancel.load(Ordering::Acquire)
                    && (revision.is_none() || revision == ports.clipboard.current_change_id())
            };
            let write = ports.clipboard.write_for_paste(&request, &ready)?;
            Ok(matches!(
                write,
                ipaste_platform::ports::PasteWrite::Written(_)
            ))
        })
    }

    pub(crate) fn local_ocr_ready(&self, mode: OcrMode) -> UiTask<bool> {
        let ocr = Arc::clone(&self.ocr);
        UiTask::spawn_typed(move || ocr.local_models_ready(mode))
    }

    /// 查询本地 OCR 模型安装状态（逐文件哈希校验属阻塞 I/O，走独立线程）。
    pub fn ocr_model_status(&self, mode: OcrMode) -> UiTask<OcrModelStatus> {
        let ocr = Arc::clone(&self.ocr);
        UiTask::spawn_blocking(move || Ok(ocr.model_status(mode)))
    }

    /// 下载并安装指定模式的本地 OCR 模型；进度回调入参为 `(已读字节, 清单声明大小)`。
    pub fn install_ocr_models(
        &self,
        mode: OcrMode,
        on_progress: Arc<dyn Fn(u64, u64) + Send + Sync>,
    ) -> UiTask<InstalledModel> {
        self.install_ocr_models_cancellable(mode, on_progress, Arc::new(AtomicBool::new(false)))
    }

    pub fn install_ocr_models_cancellable(
        &self,
        mode: OcrMode,
        on_progress: Arc<dyn Fn(u64, u64) + Send + Sync>,
        cancel: Arc<AtomicBool>,
    ) -> UiTask<InstalledModel> {
        let ocr = Arc::clone(&self.ocr);
        UiTask::spawn_blocking(move || {
            ocr.install_models_cancellable(mode, on_progress, cancel)
                .map_err(|error| error.to_string())
        })
    }

    /// 删除指定模式的本地 OCR 模型（先丢弃引擎缓存，再删模型目录）。
    pub fn remove_ocr_models(&self, mode: OcrMode) -> UiTask<()> {
        let ocr = Arc::clone(&self.ocr);
        UiTask::spawn_blocking(move || ocr.remove_models(mode).map_err(|error| error.to_string()))
    }

    /// 冻结全部显示器并开始一个截图会话。
    pub fn begin_screenshot(&self) -> UiTask<ScreenshotBegin> {
        let ocr = Arc::clone(&self.ocr);
        UiTask::spawn_typed(move || {
            ocr.begin_screenshot()
                .map_err(|error| capture_app_error(&error))
        })
    }

    /// 裁剪选区并编码为 PNG；成功后会话即被释放。
    pub fn crop_screenshot(
        &self,
        session_id: u64,
        selection: LogicalSelection,
    ) -> UiTask<ScreenshotCrop> {
        let ocr = Arc::clone(&self.ocr);
        UiTask::spawn_typed(move || {
            ocr.crop_screenshot(session_id, &selection)
                .map_err(|error| capture_app_error(&error))
        })
    }

    /// 取消截图会话并释放冻结帧，返回是否确有会话被释放。
    ///
    /// 同步且极短，供遮罩窗关闭时直接调用。会取截图会话锁：若另一线程上的
    /// `begin_screenshot` 正在冻结屏幕，本调用会等它完成，因此不得在 GPUI 主线程、
    /// 且有 [`Self::begin_screenshot`] 在途时调用。
    pub fn cancel_screenshot(&self, session_id: u64) -> bool {
        self.ocr.cancel_screenshot(session_id)
    }

    /// 释放当前活动的截图会话（无需会话 id），返回是否确有会话被释放。
    ///
    /// 用于找回孤儿会话：`begin_screenshot` 的任务未被等待就被丢弃，或取消先于
    /// `begin` 完成而到达。锁语义与 [`Self::cancel_screenshot`] 相同：不得在
    /// GPUI 主线程、且有 [`Self::begin_screenshot`] 在途时调用。
    pub fn cancel_active_screenshot(&self) -> bool {
        self.ocr.cancel_active_screenshot()
    }

    /// [`Self::cancel_screenshot`] 的异步形式：在独立线程上释放会话，返回是否确有会话被释放。
    ///
    /// 若另一线程上的 [`Self::begin_screenshot`] 正在冻结屏幕，本任务会排队等它完成后
    /// 再释放会话，而不是卡住 GPUI 主线程。流程编排只应使用这一形式。
    pub fn cancel_screenshot_async(&self, session_id: u64) -> UiTask<bool> {
        let ocr = Arc::clone(&self.ocr);
        UiTask::spawn_blocking(move || Ok(ocr.cancel_screenshot(session_id)))
    }

    /// [`Self::cancel_active_screenshot`] 的异步形式，锁语义与排队行为同
    /// [`Self::cancel_screenshot_async`]：用于收回孤儿会话而不阻塞 GPUI 主线程。
    pub fn cancel_active_screenshot_async(&self) -> UiTask<bool> {
        let ocr = Arc::clone(&self.ocr);
        UiTask::spawn_blocking(move || Ok(ocr.cancel_active_screenshot()))
    }

    /// 把截图 PNG 作为图片片段写入历史，并像剪贴板轮询一样发布 `ClipboardCaptured`。
    pub fn insert_image_clip(&self, png: Vec<u8>, width: u32, height: u32) -> UiTask<ClipItem> {
        self.dispatch(move |store, _ports, events| {
            let (clip, total_count, was_inserted) =
                store.insert_captured_item(CapturedClipboardItem {
                    clip_type: "image".to_string(),
                    content_hash: hash_bytes(&png),
                    preview_text: format!("{width} x {height}"),
                    text: String::new(),
                    image_bytes: Some(png),
                    display_name: None,
                })?;
            if was_inserted {
                events.publish(AppEvent::ClipboardCaptured {
                    clip: clip.clone(),
                    total_count,
                });
            }
            Ok(clip)
        })
    }

    /// 用指定引擎识别一张截图 PNG；结果永远返回 `OcrResult`，失败以 `error` 字段表示。
    pub fn recognize_ocr(
        &self,
        generation: u64,
        png: Vec<u8>,
        mode: OcrMode,
        engine: OcrEngineId,
        language: OcrLanguage,
    ) -> UiTask<OcrResult> {
        self.recognize_ocr_cancellable(
            generation,
            png,
            mode,
            engine,
            language,
            Arc::new(AtomicBool::new(false)),
        )
    }

    /// [`Self::recognize_ocr`] 的可取消形式：`cancel` 原样交给引擎，结果窗在关闭、
    /// 切换引擎或语言、显式取消时置位，使在途识别尽快以 `Cancelled` 结束。
    ///
    /// OpenAI 兼容引擎走后台工作线程：在那里读取各接口的明文密钥并直接发起请求，
    /// 密钥不会离开后台线程。其余引擎在 `OcrShared` 的专用线程上识别。
    pub fn recognize_ocr_cancellable(
        &self,
        generation: u64,
        png: impl Into<Arc<Vec<u8>>>,
        mode: OcrMode,
        engine: OcrEngineId,
        language: OcrLanguage,
        cancel: Arc<AtomicBool>,
    ) -> UiTask<OcrResult> {
        if cancel.load(Ordering::Acquire) {
            let (sender, task) = UiTask::channel();
            sender.send(Ok(cancelled_result(generation, engine)));
            return task;
        }
        // The result window retains the image for retries. Make any full-size
        // copy needed by a local engine on its worker, outside the GPUI thread.
        let png = png.into();
        if engine == OcrEngineId::Openai {
            // 两段式：核心 worker 只负责读取明文配置（很快），随后把配置按值移交给
            // 专用线程发起网络请求。这样即使云端接口长时间无响应，也不会占住
            // 唯一的 worker 线程而拖住其他命令。密钥全程只在后台线程之间按值传递。
            let pending = Arc::clone(&cancel);
            let config = self.dispatch(move |store, _, _| {
                if pending.load(Ordering::Acquire) {
                    return Ok(None);
                }
                store.cloud_ocr_unmasked().map(Some)
            });
            return UiTask::spawn_blocking(move || {
                let Some(config) = config.recv().map_err(|err| err.to_string())? else {
                    return Ok(cancelled_result(generation, engine));
                };
                Ok(recognize_with_cloud(
                    generation, &png, language, &config, &cancel,
                ))
            });
        }
        let ocr = Arc::clone(&self.ocr);
        UiTask::spawn_blocking(move || {
            if cancel.load(Ordering::Acquire) {
                return Ok(cancelled_result(generation, engine));
            }
            Ok(ocr.recognize(
                generation,
                Arc::unwrap_or_clone(png),
                mode,
                engine,
                language,
                cancel,
            ))
        })
    }

    pub(crate) fn last_panel_category(&self) -> Option<String> {
        self.last_panel_category.lock().ok()?.clone()
    }

    pub(crate) fn remember_panel_category(&self, id: Option<String>) {
        if let Ok(mut last) = self.last_panel_category.lock() {
            *last = id;
        }
    }

    pub(crate) fn forget_panel_target(&mut self) {
        self.paste_target = None;
        if let Some(id) = self.panel_session {
            // A delayed blur from the old view must not revoke the new view.
            let next = id.wrapping_add(1);
            if self
                .active_panel
                .compare_exchange(id, next, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
            {
                self.panel_session = Some(next);
            }
        }
    }

    /// 在主面板显示前记录当前外部焦点窗口/应用，用于后续回贴恢复焦点。
    pub fn for_panel(&self) -> Self {
        let session = self
            .active_panel
            .fetch_add(1, Ordering::SeqCst)
            .wrapping_add(1);
        Self {
            panel_session: Some(session),
            paste_target: self.paste.capture_frontmost_target().map(Arc::new),
            ..self.clone()
        }
    }

    /// 仅当隔离库为空时写入 8 条多类型合成示例记录与 2 个演示分类，方便冒烟测试。
    pub fn seed_demo_if_empty(&self) -> UiTask<usize> {
        self.dispatch(|store, _, _| {
            let snap = store.snapshot()?;
            if !snap.page.clips.is_empty() {
                return Ok(0);
            }

            let samples: [(&str, &str, Option<&str>); 8] = [
                (
                    "text",
                    "iPaste GPUI 1.0.0 native preview ready for Windows & macOS smoke testing.",
                    Some("Release Note"),
                ),
                (
                    "text",
                    "中文检索与输入法候选窗测试：按下 Enter 粘贴，Escape 先清空搜索词。",
                    Some("中文示例"),
                ),
                (
                    "text",
                    "日本語とコードスニペット: 検索テストとカテゴリ切替の確認用データ",
                    Some("日本語サンプル"),
                ),
                (
                    "text",
                    "fn main() { println!(\"Hello from iPaste GPUI 1.0.0\"); }",
                    Some("Rust Snippet"),
                ),
                (
                    "link",
                    "https://example.invalid/ipaste-gpui-1.0.0",
                    Some("Preview Endpoint"),
                ),
                ("color", "#0F766E", Some("Accent Teal")),
                (
                    "text",
                    "# Checklist\n- Main panel Top/Side layout\n- CJK IME composition\n- Search fallback",
                    Some("Smoke Checklist"),
                ),
                (
                    "text",
                    "🚀 GPUI 1.0.0 native preview — zero WebView2 dependency",
                    Some("Emoji Sample"),
                ),
            ];

            let mut inserted_ids = Vec::with_capacity(samples.len());
            for (clip_type, body, display_name) in samples {
                let preview_text = body.lines().next().unwrap_or(body).to_string();
                let (clip, _, _) = store.insert_captured_item(CapturedClipboardItem {
                    clip_type: clip_type.to_string(),
                    content_hash: hash_text(body),
                    preview_text,
                    text: body.to_string(),
                    image_bytes: None,
                    display_name: display_name.map(str::to_string),
                })?;
                inserted_ids.push(clip.id);
            }

            let cat_common = store.create_category("常用片段".to_string(), "#0F766E".to_string())?;
            let cat_code = store.create_category("开发代码".to_string(), "#0284C7".to_string())?;
            if let Some(id) = inserted_ids.get(1) {
                store.save_clip_to_category(id, &cat_common.id)?;
            }
            if let Some(id) = inserted_ids.get(3) {
                store.save_clip_to_category(id, &cat_code.id)?;
            }

            Ok(inserted_ids.len())
        })
    }
}

/// 原生应用运行时上下文：私有构造，唯一创建路径是 `AppBootstrap::start`。
pub struct AppContext {
    config: NativeAppConfig,
    paths: AppPaths,
    ports: Arc<PlatformPorts>,
    events: EventBus,
    commands: AppCommands,
    worker: Mutex<Option<JoinHandle<()>>>,
    clipboard_poller: Mutex<Option<JoinHandle<()>>>,
    clipboard_polling: Arc<AtomicBool>,
    store: Mutex<Option<Store>>,
    lock: Mutex<Option<SingleInstanceLock>>,
    shutdown_log: Arc<Mutex<Vec<&'static str>>>,
    /// 设备同步；预览模式下未启动（`registry` 为空），所有同步操作返回「未启动」。
    /// 同步运行时的所有者。关闭需要可变访问，而 `shutdown` 只有 `&self`。
    sync: Mutex<crate::sync::SyncOwner>,
}

impl AppContext {
    /// 私有构造（仅 `crate::bootstrap` 可调用）：接收已获取的 `SingleInstanceLock` 与已打开的 `Store`。
    pub(crate) fn open(
        paths: AppPaths,
        ports: PlatformPorts,
        lock: SingleInstanceLock,
        config: NativeAppConfig,
        store: Store,
    ) -> Self {
        let ports = Arc::new(ports);
        let events = EventBus::new(64);
        let (tx, rx) = mpsc::channel::<WorkJob>();
        let accepting = Arc::new(AtomicBool::new(true));
        let shutdown_log = Arc::new(Mutex::new(Vec::new()));

        let worker_store = store.clone();
        let worker_ports = Arc::clone(&ports);
        let worker_events = events.clone();
        let worker_log = Arc::clone(&shutdown_log);

        let handle = thread::Builder::new()
            .name("ipaste-core-worker".to_string())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    job(&worker_store, &worker_ports, &worker_events);
                }
                if let Ok(mut log) = worker_log.lock() {
                    log.push("worker_stopped");
                }
            })
            .expect("spawn ipaste-core-worker failed");

        let commands = AppCommands {
            tx: Arc::new(Mutex::new(Some(tx))),
            hotkeys: Arc::clone(&ports.hotkeys),
            paste: Arc::clone(&ports.paste),
            clipboard: Arc::clone(&ports.clipboard),
            paste_target: None,
            active_panel: Arc::new(AtomicU64::new(0)),
            panel_session: None,
            last_panel_category: Arc::default(),
            production: config.data_profile.is_production(),
            append_timeout_secs: Arc::new(AtomicU64::new(
                ipaste_core::util::DEFAULT_APPEND_COPY_TIMEOUT_MINUTES as u64 * 60,
            )),
            accepting,
            latest_query_request_id: Arc::new(AtomicU64::new(0)),
            sync: Arc::new(Mutex::new(None)),
            ocr: Arc::new(OcrShared::new(
                paths.ocr_dir.clone(),
                Arc::clone(&ports.screenshot),
            )),
        };

        let clipboard_polling = Arc::new(AtomicBool::new(false));
        let sync = if config.data_profile.is_production() {
            let clipboard: Arc<dyn ipaste_platform::ports::ClipboardPort> =
                Arc::clone(&ports.clipboard);
            crate::sync::start(
                store.clone(),
                Arc::clone(&ports.credentials),
                clipboard,
                events.wakeup(),
            )
        } else {
            crate::sync::SyncOwner::inactive()
        };

        let clipboard_poller = if config.data_profile.is_production() {
            clipboard_polling.store(true, Ordering::SeqCst);
            let poll_flag = Arc::clone(&clipboard_polling);
            let poll_store = store.clone();
            let poll_ports = Arc::clone(&ports);
            let poll_events = events.clone();
            let poll_sync = sync.shared();
            let timeout = commands.append_timeout_secs.clone();
            let h = thread::Builder::new()
                .name("ipaste-clipboard-poller".to_string())
                .spawn(move || {
                    let mut cursor = crate::capture::Cursor::new(poll_ports.clipboard.as_ref());
                    if let Ok(settings) = poll_store.settings() {
                        timeout.store(
                            settings.append_copy_timeout_minutes as u64 * 60,
                            Ordering::Relaxed,
                        );
                    }
                    while poll_flag.load(Ordering::Relaxed) {
                        thread::park_timeout(std::time::Duration::from_millis(250));
                        if !poll_flag.load(Ordering::Relaxed) {
                            break;
                        }
                        poll_sync.expire_append(std::time::Duration::from_secs(
                            timeout.load(Ordering::Relaxed),
                        ));
                        cursor.poll(
                            poll_ports.clipboard.as_ref(),
                            &poll_store,
                            &poll_events,
                            &poll_sync,
                            &*poll_sync,
                        );
                    }
                })
                .ok();
            h
        } else {
            None
        };
        if let Ok(mut slot) = commands.sync.lock() {
            *slot = Some(sync.shared());
        }

        Self {
            config,
            paths,
            ports,
            events,
            commands,
            worker: Mutex::new(Some(handle)),
            clipboard_poller: Mutex::new(clipboard_poller),
            clipboard_polling,
            store: Mutex::new(Some(store)),
            lock: Mutex::new(Some(lock)),
            shutdown_log,
            sync: Mutex::new(sync),
        }
    }

    pub fn config(&self) -> &NativeAppConfig {
        &self.config
    }

    pub fn paths(&self) -> &AppPaths {
        &self.paths
    }

    pub fn commands(&self) -> AppCommands {
        self.commands.clone()
    }

    pub fn subscribe(&self) -> EventBus {
        self.events.clone()
    }

    pub fn sync(&self) -> Arc<crate::sync::SyncShared> {
        self.sync
            .lock()
            .map(|owner| owner.shared())
            .unwrap_or_else(|_| Arc::new(crate::sync::SyncShared::inactive()))
    }

    /// 有序且幂等的关闭：
    /// 1. 停止接收新请求；
    /// 2. 注销平台热键/监听；
    /// 3. 停止设备同步（必须先于释放 Store）；
    /// 4. 关闭工作队列并等待 worker 线程退出；
    /// 5. 释放 Store；
    /// 6. 释放 `SingleInstanceLock`。
    pub fn shutdown(&self) {
        if !self.commands.accepting.swap(false, Ordering::SeqCst) {
            return;
        }
        if let Ok(mut log) = self.shutdown_log.lock() {
            log.push("stop_ingress");
        }
        self.clipboard_polling.store(false, Ordering::SeqCst);
        if let Ok(poller) = self.clipboard_poller.lock() {
            if let Some(handle) = poller.as_ref() {
                handle.thread().unpark();
            }
        }
        self.ports.hotkeys.shutdown();
        if let Ok(mut log) = self.shutdown_log.lock() {
            log.push("unregister_platform");
        }
        // 同步的后台任务仍在读写 Store，必须先于 Store 停止。
        if let Ok(mut owner) = self.sync.lock() {
            owner.shutdown();
        }
        if let Ok(mut log) = self.shutdown_log.lock() {
            log.push("sync_stopped");
        }
        if let Ok(mut guard) = self.clipboard_poller.lock() {
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
        }
        if let Ok(mut guard) = self.commands.tx.lock() {
            guard.take();
        }
        if let Ok(mut guard) = self.worker.lock() {
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
        }
        if let Ok(mut guard) = self.store.lock() {
            guard.take();
            if let Ok(mut log) = self.shutdown_log.lock() {
                log.push("store_dropped");
            }
        }
        if let Ok(mut guard) = self.lock.lock() {
            guard.take();
            if let Ok(mut log) = self.shutdown_log.lock() {
                log.push("lock_released");
            }
        }
    }

    /// 供生命周期测试断言有序关闭序列。
    pub fn shutdown_trace(&self) -> Vec<&'static str> {
        self.shutdown_log
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }
}

impl Drop for AppContext {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod ocr_command_tests {
    use super::*;

    #[test]
    fn queued_auto_copy_rechecks_cancellation_and_revision_before_writing() {
        let dir = tempfile::tempdir().unwrap();
        let app = crate::app::start_preview_context(dir.path().to_owned()).unwrap();
        let commands = app.commands();
        let (release, blocked) = mpsc::channel();
        let wait = commands.dispatch(move |_, _, _| {
            blocked
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            Ok(())
        });
        let cancelled = Arc::new(AtomicBool::new(false));
        let queued = commands.copy_ocr_result_if_current("old".into(), None, cancelled.clone());
        cancelled.store(true, Ordering::Release);
        release.send(()).unwrap();
        wait.recv().unwrap();
        assert!(!queued.recv().unwrap());
        let active = Arc::new(AtomicBool::new(false));
        assert!(!commands
            .copy_ocr_result_if_current("stale".into(), Some(42), active.clone())
            .recv()
            .unwrap());
        assert!(commands
            .copy_ocr_result_if_current("ok".into(), commands.clipboard_revision(), active)
            .recv()
            .unwrap());
        assert!(
            commands
                .copy_text("explicit".into())
                .recv()
                .unwrap()
                .copied_to_clipboard
        );
    }

    #[test]
    fn pre_cancelled_ocr_returns_without_loading_an_image_or_profile() {
        let dir = tempfile::tempdir().unwrap();
        let app = crate::app::start_preview_context(dir.path().to_owned()).unwrap();
        for engine in [OcrEngineId::Local, OcrEngineId::Openai, OcrEngineId::Manga] {
            let task = app.commands().recognize_ocr_cancellable(
                3,
                vec![],
                OcrMode::Fast,
                engine,
                OcrLanguage::Auto,
                Arc::new(AtomicBool::new(true)),
            );
            assert_eq!(
                task.try_recv().unwrap().unwrap(),
                cancelled_result(3, engine)
            );
        }
    }
}
