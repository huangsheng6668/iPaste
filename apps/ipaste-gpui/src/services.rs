//! 不透明 `UiTask<T>`、类型化 `AppCommands` 与私有 `AppContext::open`（Foundation Task 8）。
//!
//! 设计约束：
//! - 后台工作线程执行所有 SQLite / 剪贴板 / 粘贴调用，绝不在 GPUI 主线程同步阻塞；
//! - 不向 UI 暴露任何 Tokio runtime、线程句柄或明文凭据；
//! - `AppContext::open` 仅对 `bootstrap` 模块可见，强制全部启动经由 `AppBootstrap::start`；
//! - 有序关闭：停止接单 → 注销平台热键/监听 → 回收工作线程 → 释放 Store 与 `SingleInstanceLock`（幂等）。

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};

use ipaste_core::error::AppError;
use ipaste_core::events::AppEvent;
use ipaste_core::model::{
    AppSettings, Category, CategoryItem, ClipItem, ClipPage, CollectionKind, CoreSnapshot,
    PasteRequest, PasteResult, SearchResult, SettingsPatch,
};
use ipaste_core::store::Store;
use ipaste_platform::instance::SingleInstanceLock;
use ipaste_platform::paths::{AppPaths, DataProfile};
use ipaste_platform::ports::PlatformPorts;

use crate::events::EventBus;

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

/// 不透明单次消费任务句柄：封装后台 worker 完成结果，供 GPUI 异步任务或测试消费。
pub struct UiTask<T> {
    rx: mpsc::Receiver<Result<T, AppError>>,
}

impl<T> UiTask<T> {
    fn from_receiver(rx: mpsc::Receiver<Result<T, AppError>>) -> Self {
        Self { rx }
    }

    fn failed(err: AppError) -> Self {
        let (tx, rx) = mpsc::channel();
        let _ = tx.send(Err(err));
        Self { rx }
    }

    /// 阻塞等待结果（供后台/测试消费；GPUI 视图应通过 `BackgroundExecutor` 轮询或异步桥接）。
    pub fn recv(self) -> Result<T, AppError> {
        self.rx
            .recv()
            .map_err(|_| AppError::internal("后台服务已关闭，请求未完成"))?
    }

    /// 非阻塞轮询结果。
    pub fn try_recv(&self) -> Option<Result<T, AppError>> {
        self.rx.try_recv().ok()
    }
}

type WorkJob = Box<dyn FnOnce(&Store, &PlatformPorts, &EventBus) + Send + 'static>;

/// 供 UI 持有的类型化命令句柄（不含 Tokio runtime、不含明文凭据句柄）。
#[derive(Clone)]
pub struct AppCommands {
    tx: Arc<Mutex<Option<mpsc::Sender<WorkJob>>>>,
    accepting: Arc<AtomicBool>,
    latest_history_request_id: Arc<AtomicU64>,
    latest_search_request_id: Arc<AtomicU64>,
}

impl AppCommands {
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
        let (res_tx, res_rx) = mpsc::channel();
        let job: WorkJob = Box::new(move |store, ports, events| {
            let outcome = f(store, ports, events);
            if let Err(ref err) = outcome {
                events.publish(AppEvent::from_error(None, err));
            }
            let _ = res_tx.send(outcome);
        });
        if sender.send(job).is_err() {
            return UiTask::failed(AppError::internal("后台工作队列已关闭"));
        }
        UiTask::from_receiver(res_rx)
    }

    pub fn snapshot(&self) -> UiTask<CoreSnapshot> {
        self.dispatch(|store, _, _| store.snapshot())
    }

    pub fn list_history_page(
        &self,
        request_id: u64,
        offset: usize,
        limit: usize,
        search: String,
        type_filter: String,
    ) -> UiTask<Option<ClipPage>> {
        self.latest_history_request_id
            .fetch_max(request_id, Ordering::SeqCst);
        let latest = Arc::clone(&self.latest_history_request_id);
        self.dispatch(move |store, _, events| {
            if request_id < latest.load(Ordering::SeqCst) {
                return Ok(None);
            }
            let page = store.list_clips_page(offset, limit, &search, &type_filter)?;
            if request_id < latest.load(Ordering::SeqCst) {
                return Ok(None);
            }
            events.publish(AppEvent::HistoryPageLoaded {
                request_id,
                page: page.clone(),
            });
            Ok(Some(page))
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
        self.latest_search_request_id
            .fetch_max(request_id, Ordering::SeqCst);
        let latest = Arc::clone(&self.latest_search_request_id);
        self.dispatch(move |store, _, _| {
            if request_id < latest.load(Ordering::SeqCst) {
                return Ok(None);
            }
            let res = store.search_with_fallback(offset, limit, &search, &type_filter)?;
            if request_id < latest.load(Ordering::SeqCst) {
                return Ok(None);
            }
            Ok(Some(res))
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
        self.dispatch(move |store, _, _| store.update_clip_content(&id, collection, text))
    }

    pub fn list_categories(&self) -> UiTask<Vec<Category>> {
        self.dispatch(|store, _, _| store.list_categories())
    }

    pub fn list_category_items(&self, category_id: String) -> UiTask<Vec<CategoryItem>> {
        self.dispatch(move |store, _, _| store.list_category_items(&category_id))
    }

    pub fn save_clip_to_category(
        &self,
        clip_id: String,
        category_id: String,
    ) -> UiTask<CategoryItem> {
        self.dispatch(move |store, _, _| store.save_clip_to_category(&clip_id, &category_id))
    }

    pub fn delete_clip(&self, id: String) -> UiTask<bool> {
        self.dispatch(move |store, _, _| store.delete_clip(&id))
    }

    pub fn update_settings(&self, patch: SettingsPatch) -> UiTask<AppSettings> {
        self.dispatch(move |store, _, events| {
            let settings = store.apply_settings_patch(patch)?;
            events.publish(AppEvent::SettingsUpdated {
                settings: settings.clone(),
            });
            Ok(settings)
        })
    }

    /// 独立快捷键更新命令：先让平台注册新快捷键，冲突时直接失败回滚，不写入 Store。
    pub fn update_main_shortcut(&self, shortcut: String) -> UiTask<AppSettings> {
        self.dispatch(move |store, ports, events| {
            ports.hotkeys.update_main_shortcut(&shortcut)?;
            let settings = store.update_shortcut(shortcut)?;
            events.publish(AppEvent::SettingsUpdated {
                settings: settings.clone(),
            });
            Ok(settings)
        })
    }

    pub fn update_ocr_shortcut(&self, shortcut: String) -> UiTask<AppSettings> {
        self.dispatch(move |store, ports, events| {
            ports.hotkeys.update_ocr_shortcut(&shortcut)?;
            let settings = store.update_ocr_shortcut(shortcut)?;
            events.publish(AppEvent::SettingsUpdated {
                settings: settings.clone(),
            });
            Ok(settings)
        })
    }

    pub fn apply_clip(&self, request_id: u64, request: PasteRequest) -> UiTask<PasteResult> {
        self.dispatch(move |_store, ports, events| {
            let result = ports.paste.apply_clip(&request)?;
            events.publish(AppEvent::PasteCompleted {
                request_id,
                result: result.clone(),
            });
            Ok(result)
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
    store: Mutex<Option<Store>>,
    lock: Mutex<Option<SingleInstanceLock>>,
    shutdown_log: Arc<Mutex<Vec<&'static str>>>,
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
            accepting,
            latest_history_request_id: Arc::new(AtomicU64::new(0)),
            latest_search_request_id: Arc::new(AtomicU64::new(0)),
        };

        Self {
            config,
            paths,
            ports,
            events,
            commands,
            worker: Mutex::new(Some(handle)),
            store: Mutex::new(Some(store)),
            lock: Mutex::new(Some(lock)),
            shutdown_log,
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

    /// 有序且幂等的关闭：
    /// 1. 停止接收新请求；
    /// 2. 注销平台热键/监听；
    /// 3. 关闭工作队列并等待 worker 线程退出；
    /// 4. 释放 Store；
    /// 5. 释放 `SingleInstanceLock`。
    pub fn shutdown(&self) {
        if !self.commands.accepting.swap(false, Ordering::SeqCst) {
            return;
        }
        if let Ok(mut log) = self.shutdown_log.lock() {
            log.push("stop_ingress");
        }
        self.ports.hotkeys.unregister_all();
        if let Ok(mut log) = self.shutdown_log.lock() {
            log.push("unregister_platform");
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
