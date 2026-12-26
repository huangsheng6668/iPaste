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
use ipaste_core::store::Store;
use ipaste_core::util::{clean_shortcut_portable, hash_bytes, hash_text, shortcuts_conflict};
use ipaste_ocr::installer::source::OcrModelStatus;
use ipaste_ocr::installer::InstalledModel;
use ipaste_ocr::types::{OcrEngineId, OcrLanguage, OcrResult};
use ipaste_platform::capture::LogicalSelection;
use ipaste_platform::instance::SingleInstanceLock;
use ipaste_platform::paths::{AppPaths, DataProfile};
use ipaste_platform::permissions::{PermissionKind, PermissionSnapshot};
use ipaste_platform::ports::PlatformPorts;

use crate::events::EventBus;
use crate::ocr_runtime::{
    capture_app_error, recognize_with_cloud, OcrShared, ScreenshotBegin, ScreenshotCrop,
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
    accepting: Arc<AtomicBool>,
    latest_history_request_id: Arc<AtomicU64>,
    latest_search_request_id: Arc<AtomicU64>,
    /// 设备同步句柄；同步启动后填入，预览模式下始终为空。
    sync: Arc<Mutex<Option<Arc<crate::sync::SyncShared>>>>,
    /// OCR 运行时共享状态：截图会话、模型管理与本地引擎。
    ocr: Arc<OcrShared>,
}

impl AppCommands {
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
        self.latest_history_request_id
            .load(Ordering::SeqCst)
            .max(self.latest_search_request_id.load(Ordering::SeqCst))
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

    pub fn delete_category_item(&self, id: String) -> UiTask<bool> {
        self.dispatch(move |store, _, _| store.delete_category_item(&id))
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
            let settings = store.update_shortcut(cleaned)?;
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
            let settings = store.update_ocr_shortcut(cleaned)?;
            events.publish(AppEvent::SettingsUpdated {
                settings: settings.clone(),
            });
            Ok(settings)
        })
    }

    /// 录制快捷键期间临时暂停/恢复全局热键监听，避免按下旧组合键误唤起主面板。
    pub fn set_hotkeys_enabled(&self, enabled: bool) -> UiTask<()> {
        self.dispatch(move |_store, ports, _| ports.hotkeys.set_enabled(enabled))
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

    /// 更新 OCR 识别语言偏好（如 `auto` / `zh-CN` / `en` / `ja` / `ko`）。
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
        self.dispatch(move |_store, ports, events| {
            let result = ports.paste.apply_clip(&request)?;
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
        let ocr = Arc::clone(&self.ocr);
        UiTask::spawn_blocking(move || {
            ocr.install_models(mode, on_progress)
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
        png: Vec<u8>,
        mode: OcrMode,
        engine: OcrEngineId,
        language: OcrLanguage,
        cancel: Arc<AtomicBool>,
    ) -> UiTask<OcrResult> {
        if engine == OcrEngineId::Openai {
            // 两段式：核心 worker 只负责读取明文配置（很快），随后把配置按值移交给
            // 专用线程发起网络请求。这样即使云端接口长时间无响应，也不会占住
            // 唯一的 worker 线程而拖住其他命令。密钥全程只在后台线程之间按值传递。
            let config = self.dispatch(move |store, _ports, _events| store.cloud_ocr_unmasked());
            return UiTask::spawn_blocking(move || {
                let config = config.recv().map_err(|err| err.to_string())?;
                Ok(recognize_with_cloud(
                    generation, &png, language, &config, &cancel,
                ))
            });
        }
        let ocr = Arc::clone(&self.ocr);
        UiTask::spawn_blocking(move || {
            Ok(ocr.recognize(generation, png, mode, engine, language, cancel))
        })
    }

    /// 在主面板显示前记录当前外部焦点窗口/应用，用于后续回贴恢复焦点。
    pub fn capture_frontmost_target(&self) {
        std::mem::drop(self.dispatch(move |_store, ports, _| {
            ports.paste.capture_frontmost_target();
            Ok(())
        }));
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
            accepting,
            latest_history_request_id: Arc::new(AtomicU64::new(0)),
            latest_search_request_id: Arc::new(AtomicU64::new(0)),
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
            crate::sync::start(store.clone(), Arc::clone(&ports.credentials), clipboard)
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
            let h = thread::Builder::new()
                .name("ipaste-clipboard-poller".to_string())
                .spawn(move || {
                    let mut last_change_id = poll_ports.clipboard.current_change_id();
                    let mut last_hash: Option<String> = None;
                    while poll_flag.load(Ordering::Relaxed) {
                        thread::sleep(std::time::Duration::from_millis(250));
                        if !poll_flag.load(Ordering::Relaxed) {
                            break;
                        }
                        let cur_change_id = poll_ports.clipboard.current_change_id();
                        if cur_change_id.is_some() && cur_change_id == last_change_id {
                            continue;
                        }
                        last_change_id = cur_change_id;
                        if poll_ports.clipboard.is_self_write(cur_change_id, None) {
                            continue;
                        }
                        let Ok(Some(item)) = poll_ports.clipboard.read_current() else {
                            continue;
                        };
                        if last_hash.as_deref() == Some(item.content_hash.as_str()) {
                            continue;
                        }
                        if poll_ports
                            .clipboard
                            .is_self_write(cur_change_id, Some(item.content_hash.as_str()))
                        {
                            last_hash = Some(item.content_hash);
                            continue;
                        }
                        last_hash = Some(item.content_hash.clone());
                        if let Ok((clip, total_count, true)) = poll_store.insert_captured_item(item)
                        {
                            poll_sync.fan_out(clip.clone());
                            poll_events.publish(AppEvent::ClipboardCaptured { clip, total_count });
                        }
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
        self.ports.hotkeys.unregister_all();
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
