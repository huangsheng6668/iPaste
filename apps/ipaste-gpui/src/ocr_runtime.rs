//! OCR 运行时共享状态：截图会话、本地模型管理（安装/删除/状态）与本地引擎识别。
//!
//! 设计约束：
//! - 同一时刻只允许一个截图会话；`begin_screenshot` 持会话锁期间完成整屏冻结，
//!   `crop_screenshot` 取到裁剪像素后立即释放会话（失败不释放，可换选区重试）；
//! - 每种 `OcrMode` 常驻一个 `PaddleEngine`（引擎自带模型权重与空闲卸载线程），绝不按请求重建；
//! - 每种模式独立暂存，安装/删除独占该模式，状态与推理只读；
//! - 这里所有方法都是阻塞调用（抓屏、PNG 编码、推理、HTTPS 下载），只能经
//!   `UiTask::spawn_blocking` 在独立线程上执行，绝不在核心 worker 或 GPUI 主线程运行；
//! - 错误与事件绝不携带图片字节、识别正文或凭据。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::Duration;

use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
use ipaste_core::error::AppError;
use ipaste_core::model::{CloudOcrSettings, OcrMode};
use ipaste_ocr::installer::source::{
    install_paddle_models, manifest_sources, paddle_model_status, remove_paddle_models,
    HttpFetcher, OcrModelStatus,
};
use ipaste_ocr::installer::{validate_image_source, InstalledModel};
use ipaste_ocr::openai::OpenAiOcrClient;
use ipaste_ocr::types::{OcrEngineId, OcrError, OcrLanguage, OcrRequest, OcrResult, OcrSource};
use ipaste_platform::capture::{
    CaptureError, DisplayFrame, LogicalSelection, PhysicalRect, ScreenshotCapturePort,
    ScreenshotCoordinator, DEFAULT_MAX_SESSION_FRAME_BYTES,
};

#[cfg(target_os = "windows")]
use std::collections::HashMap;

#[cfg(target_os = "windows")]
use ipaste_ocr::dispatch::OcrEnginePort;

#[cfg(target_os = "windows")]
use ipaste_ocr::engine::paddle::PaddleEngine;

/// 模型下载连接超时。
const MODEL_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// 单个模型文件请求超时（清单请求固定 8 秒，由 `HttpFetcher` 内部决定）。
const MODEL_REQUEST_TIMEOUT: Duration = Duration::from_secs(120);

/// 一次截图会话的开始结果：会话 id 与全部显示器的不可变冻结帧。
#[derive(Clone)]
pub struct ScreenshotBegin {
    pub session_id: u64,
    pub frames: Vec<Arc<DisplayFrame>>,
}

/// 一次裁剪的结果：显示器内的物理像素矩形与编码好的 PNG 字节。
pub struct ScreenshotCrop {
    pub rect: PhysicalRect,
    pub png: Vec<u8>,
}

/// OCR 运行时共享状态（由 `AppCommands` 持有；全部方法阻塞，须在独立线程调用）。
pub struct OcrShared {
    ocr_root: PathBuf,
    /// 单会话协调器；这把锁同时充当「同一时刻只有一个截图会话」的互斥点。
    sessions: Mutex<ScreenshotCoordinator>,
    /// 最近一次登记的截图会话 id。在会话锁内写入，所以活动会话（若有）的 id 必然等于它；
    /// 供不知道 id 的 `cancel_active_screenshot` 使用。
    last_session_id: AtomicU64,
    /// 同模式的状态校验与识别不能读到安装或删除中间态。
    fast_models: RwLock<()>,
    best_models: RwLock<()>,
    /// 每个 OCR 模式一个常驻引擎；仅 Windows 有 Paddle 推理实现。
    /// 键用 `mode.as_db_str()`：`OcrMode` 未实现 `Hash`，且不为此改动 `ipaste-core`。
    #[cfg(target_os = "windows")]
    engines: Mutex<HashMap<&'static str, Arc<PaddleEngine>>>,
}

impl OcrShared {
    pub fn new(ocr_root: PathBuf, screenshot: Arc<dyn ScreenshotCapturePort>) -> Self {
        Self {
            ocr_root,
            sessions: Mutex::new(ScreenshotCoordinator::new(
                screenshot,
                DEFAULT_MAX_SESSION_FRAME_BYTES,
            )),
            last_session_id: AtomicU64::new(0),
            fast_models: RwLock::new(()),
            best_models: RwLock::new(()),
            #[cfg(target_os = "windows")]
            engines: Mutex::new(HashMap::new()),
        }
    }

    /// 冻结全部显示器并开启一个截图会话；已有会话时拒绝且不再抓屏。
    pub fn begin_screenshot(&self) -> Result<ScreenshotBegin, CaptureError> {
        // 持锁冻结：保证「判断无会话 → 抓屏 → 登记会话」对并发 begin 原子
        let mut coordinator = self.lock_sessions()?;
        let session_id = coordinator.begin_session()?;
        self.last_session_id.store(session_id, Ordering::SeqCst);
        let frames = coordinator
            .session(session_id)
            .map(|session| session.frames.iter().cloned().map(Arc::new).collect())
            .unwrap_or_default();
        Ok(ScreenshotBegin { session_id, frames })
    }

    /// 从冻结帧裁剪选区并编码为 PNG；成功后立即释放会话，失败则保留会话以便重试。
    pub fn crop_screenshot(
        &self,
        session_id: u64,
        selection: &LogicalSelection,
    ) -> Result<ScreenshotCrop, CaptureError> {
        let (rect, rgba) = {
            let mut coordinator = self.lock_sessions()?;
            let crop = coordinator.crop_selection(session_id, selection)?;
            coordinator.release_session(session_id);
            crop
        };
        let png = encode_png(rect.width, rect.height, &rgba)?;
        Ok(ScreenshotCrop { rect, png })
    }

    /// 取消并释放截图会话；同步且极短（只取会话锁清空活动会话），可在 GPUI 主线程调用。
    /// 会话不存在时返回 `false`。
    pub fn cancel_screenshot(&self, session_id: u64) -> bool {
        self.lock_sessions()
            .map(|mut coordinator| coordinator.release_session(session_id))
            .unwrap_or(false)
    }

    /// 释放当前活动的截图会话（无需知道会话 id），返回是否确有会话被释放。
    ///
    /// 用于找回孤儿会话：`begin_screenshot` 的任务未被等待就被丢弃，或取消先于
    /// `begin` 完成而到达。同步且极短，锁语义与 [`Self::cancel_screenshot`] 相同：
    /// 会取会话锁，若另一线程上的 `begin_screenshot` 正在冻结屏幕，本调用会等它完成，
    /// 因此不得在 GPUI 主线程、且有 `begin` 在途时调用。若从未登记过会话或当前
    /// 没有活动会话，返回 `false`。
    pub fn cancel_active_screenshot(&self) -> bool {
        let session_id = self.last_session_id.load(Ordering::SeqCst);
        session_id != 0 && self.cancel_screenshot(session_id)
    }

    /// 查询单个模式的模型安装状态（逐文件比对大小与 SHA-256，属阻塞文件 I/O）。
    pub fn model_status(&self, mode: OcrMode) -> OcrModelStatus {
        let _read = self
            .model_ops(mode)
            .read()
            .unwrap_or_else(|e| e.into_inner());
        paddle_model_status(&self.ocr_root, mode)
    }

    pub(crate) fn local_models_ready(&self, mode: OcrMode) -> Result<bool, AppError> {
        let _read = self
            .model_ops(mode)
            .try_read()
            .map_err(|_| AppError::internal("当前模式的模型正在更新，请稍后重试"))?;
        Ok(paddle_model_status(&self.ocr_root, mode).installed)
    }

    fn begin_model_update(
        &self,
        mode: OcrMode,
    ) -> Result<std::sync::RwLockWriteGuard<'_, ()>, AppError> {
        self.model_ops(mode).try_write().map_err(|err| match err {
            std::sync::TryLockError::WouldBlock => {
                AppError::internal("该模式正在识别或更新模型，请稍后重试")
            }
            std::sync::TryLockError::Poisoned(_) => AppError::internal("模型管理锁中毒"),
        })
    }

    /// 下载并安装单个模式的模型：清单源为运行时 R2 地址（可选）加 GitHub 兜底。
    pub fn install_models(
        &self,
        mode: OcrMode,
        on_progress: Arc<dyn Fn(u64, u64) + Send + Sync>,
    ) -> Result<InstalledModel, AppError> {
        self.install_models_cancellable(mode, on_progress, Arc::new(AtomicBool::new(false)))
    }

    pub fn install_models_cancellable(
        &self,
        mode: OcrMode,
        on_progress: Arc<dyn Fn(u64, u64) + Send + Sync>,
        cancel: Arc<AtomicBool>,
    ) -> Result<InstalledModel, AppError> {
        if cancel.load(Ordering::Acquire) {
            return Err(AppError::internal("已取消模型下载"));
        }
        let _write = self.begin_model_update(mode)?;
        let http = HttpFetcher::new(MODEL_CONNECT_TIMEOUT, MODEL_REQUEST_TIMEOUT, on_progress)
            .map_err(|error| AppError::internal(format!("创建模型下载器失败：{error}")))?
            .with_cancel(cancel);
        let sources = manifest_sources(&env_ipaste_ocr_r2_base_urls(), mode);
        let installed = install_paddle_models(
            &self.ocr_root,
            mode,
            &sources,
            &|url| http.fetch_manifest(url, mode),
            &http,
        )
        .map_err(|error| AppError::internal(format!("安装 OCR 模型失败：{error}")))?;
        #[cfg(target_os = "windows")]
        self.lock_engines().remove(mode.as_db_str());
        Ok(installed)
    }

    /// 删除单个模式的模型目录（含清单缓存）；目录不存在视为已删除。
    /// 先丢弃该模式的引擎缓存，再删目录，避免引擎持有已删除文件的模型权重。
    pub fn remove_models(&self, mode: OcrMode) -> Result<(), AppError> {
        let _write = self.begin_model_update(mode)?;
        #[cfg(target_os = "windows")]
        {
            let mut engines = self.lock_engines();
            engines.remove(mode.as_db_str());
        }
        remove_paddle_models(&self.ocr_root, mode)
            .map_err(|error| AppError::internal(format!("删除 OCR 模型失败：{error}")))
    }

    /// 用指定引擎识别一张 PNG。永不返回 `Err`：引擎错误与未接线引擎都表示为带
    /// `error` 的空 `OcrResult`，`generation` 原样带回。
    pub fn recognize(
        &self,
        generation: u64,
        png: Vec<u8>,
        mode: OcrMode,
        engine: OcrEngineId,
        language: OcrLanguage,
        cancel: Arc<AtomicBool>,
    ) -> OcrResult {
        if cancel.load(Ordering::Acquire) {
            return cancelled_result(generation, engine);
        }
        let request = OcrRequest {
            generation,
            source: OcrSource::OwnedImageBytes {
                bytes: png,
                mime: "image/png".to_string(),
            },
            engine,
            language,
        };
        let outcome = match engine {
            OcrEngineId::Local => self.recognize_local(&request, mode, &cancel),
            // Manga 与 OpenAI 兼容端点在本切片尚未接线
            OcrEngineId::Manga => Err(OcrError::UnsupportedEngine("manga".to_string())),
            OcrEngineId::Openai => Err(OcrError::UnsupportedEngine("openai".to_string())),
        };
        if cancel.load(Ordering::Acquire) {
            return cancelled_result(generation, engine);
        }
        outcome.unwrap_or_else(|error| OcrResult {
            generation,
            text: String::new(),
            detected_languages: Vec::new(),
            engine_id: engine,
            words: Vec::new(),
            error: Some(error),
        })
    }

    #[cfg(target_os = "windows")]
    fn recognize_local(
        &self,
        request: &OcrRequest,
        mode: OcrMode,
        cancel: &AtomicBool,
    ) -> Result<OcrResult, OcrError> {
        let _read = self.model_ops(mode).try_read().map_err(|_| {
            OcrError::EngineFailed("当前模式的模型正在更新，请稍后重试".to_string())
        })?;
        let engine = self.paddle_engine(mode);
        let mut result = engine.recognize(request, cancel)?;
        result.generation = request.generation;
        Ok(result)
    }

    #[cfg(target_os = "windows")]
    fn paddle_engine(&self, mode: OcrMode) -> Arc<PaddleEngine> {
        // 引擎缓存只是性能缓存，锁中毒后直接复用内部状态即可
        let mut engines = self.lock_engines();
        Arc::clone(
            engines
                .entry(mode.as_db_str())
                .or_insert_with(|| Arc::new(PaddleEngine::new(self.ocr_root.clone(), mode))),
        )
    }

    #[cfg(not(target_os = "windows"))]
    fn recognize_local(
        &self,
        _request: &OcrRequest,
        _mode: OcrMode,
        _cancel: &AtomicBool,
    ) -> Result<OcrResult, OcrError> {
        Err(OcrError::UnsupportedEngine("paddle".to_string()))
    }

    fn lock_sessions(&self) -> Result<MutexGuard<'_, ScreenshotCoordinator>, CaptureError> {
        self.sessions
            .lock()
            .map_err(|_| CaptureError::CaptureFailed("截图会话锁中毒".to_string()))
    }

    fn model_ops(&self, mode: OcrMode) -> &RwLock<()> {
        match mode {
            OcrMode::Fast => &self.fast_models,
            OcrMode::Best => &self.best_models,
        }
    }

    #[cfg(target_os = "windows")]
    fn lock_engines(&self) -> MutexGuard<'_, HashMap<&'static str, Arc<PaddleEngine>>> {
        self.engines
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// 截图会话错误的稳定原因令牌：每个 `CaptureError` 变体对应唯一一个，
/// 调用方按令牌分支，不解析可读文案。
pub fn capture_error_reason(err: &CaptureError) -> &'static str {
    match err {
        CaptureError::PermissionDenied => "permission_denied",
        CaptureError::NoDisplays => "no_displays",
        CaptureError::FrameMemoryExceeded { .. } => "frame_memory_exceeded",
        CaptureError::DisplayTopologyChanged(_) => "display_topology_changed",
        CaptureError::SelectionTooSmall => "selection_too_small",
        CaptureError::Cancelled => "cancelled",
        CaptureError::ConcurrentSessionActive => "concurrent_session_active",
        CaptureError::SessionNotFound(_) => "session_not_found",
        CaptureError::InvalidFrameBuffer => "invalid_frame_buffer",
        CaptureError::CaptureFailed(_) => "capture_failed",
        CaptureError::UnsupportedPlatform => "unsupported_platform",
    }
}

/// 把截图会话错误转换为应用错误：`code()` 为 `screenshot_capture`，
/// 文案以稳定原因令牌开头、后接原有可读说明。
pub fn capture_app_error(err: &CaptureError) -> AppError {
    AppError::screenshot_capture(format!("{}: {err}", capture_error_reason(err)))
}

/// 全部截图会话错误原因令牌，顺序与 [`capture_error_reason`] 的变体一一对应。
const CAPTURE_ERROR_REASONS: [&str; 11] = [
    "permission_denied",
    "no_displays",
    "frame_memory_exceeded",
    "display_topology_changed",
    "selection_too_small",
    "cancelled",
    "concurrent_session_active",
    "session_not_found",
    "invalid_frame_buffer",
    "capture_failed",
    "unsupported_platform",
];

/// 从应用错误中取回截图会话错误的原因令牌。
///
/// 仅当 `code` 为 `screenshot_capture` 且文案以某个已知令牌加 `": "` 开头时返回 `Some`；
/// 其余情况（其他错误码、令牌未知）一律 `None`。调用方按令牌分支，不解析可读文案。
pub fn capture_error_reason_of(err: &AppError) -> Option<&'static str> {
    if err.code() != "screenshot_capture" {
        return None;
    }
    let message = err.to_string();
    CAPTURE_ERROR_REASONS
        .into_iter()
        .find(|reason| message.starts_with(&format!("{reason}: ")))
}

/// 运行时额外的模型清单源：环境变量 `IPASTE_OCR_R2_BASE_URL`（自托管 R2/CDN 地址），
/// 未设置或空白时为空，随后由 `manifest_sources` 追加 GitHub 兜底源。
pub fn env_ipaste_ocr_r2_base_urls() -> Vec<String> {
    match std::env::var("IPASTE_OCR_R2_BASE_URL") {
        Ok(value) if !value.trim().is_empty() => vec![value.trim().to_string()],
        _ => Vec::new(),
    }
}

/// 把 RGBA8 像素编码为 PNG；缓冲长度与尺寸不符视为非法冻结帧。
fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, CaptureError> {
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4));
    if expected != Some(rgba.len()) {
        return Err(CaptureError::InvalidFrameBuffer);
    }
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(rgba, width, height, ExtendedColorType::Rgba8)
        .map_err(|error| CaptureError::CaptureFailed(format!("PNG 编码失败：{error}")))?;
    Ok(png)
}

/// 云端识别连接超时。
const CLOUD_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// 云端识别整次请求超时（含模型推理时间）。
const CLOUD_REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

/// 用 OpenAI 兼容接口识别一张 PNG。必须在后台工作线程调用：`config` 含各接口的
/// 明文密钥，读取与使用都只发生在这里，绝不流向界面层、日志或事件。
///
/// 永不返回 `Err`：取消、未配置接口与请求失败都表示为带 `error` 的空 `OcrResult`。
pub(crate) fn recognize_with_cloud(
    generation: u64,
    png: &[u8],
    language: OcrLanguage,
    config: &CloudOcrSettings,
    cancel: &AtomicBool,
) -> OcrResult {
    let failed = |error: OcrError| OcrResult {
        generation,
        text: String::new(),
        detected_languages: Vec::new(),
        engine_id: OcrEngineId::Openai,
        words: Vec::new(),
        error: Some(error),
    };
    if cancel.load(Ordering::SeqCst) {
        return failed(OcrError::Cancelled);
    }
    let usable = config
        .openai_profiles
        .iter()
        .any(|profile| !profile.base_url.trim().is_empty() && !profile.model.trim().is_empty());
    if !usable {
        return failed(OcrError::UnsupportedEngine(
            "未配置可用的 OpenAI 兼容接口".to_string(),
        ));
    }

    let request = OcrRequest {
        generation,
        source: OcrSource::OwnedImageBytes {
            bytes: png.to_vec(),
            mime: "image/png".to_string(),
        },
        engine: OcrEngineId::Openai,
        language,
    };
    let outcome = validate_image_source(
        request.source,
        &[],
        1.0,
        ipaste_ocr::installer::ImageLimits::default(),
    )
    .and_then(|image| {
        OpenAiOcrClient::new(CLOUD_CONNECT_TIMEOUT, CLOUD_REQUEST_TIMEOUT).and_then(|client| {
            client.recognize_cancellable(
                generation,
                &config.openai_profiles,
                &config.active_openai_profile_id,
                &image,
                language,
                &config.custom_prompts,
                cancel,
            )
        })
    });
    if cancel.load(Ordering::Acquire) {
        return failed(OcrError::Cancelled);
    }
    match outcome {
        Ok(mut result) => {
            result.generation = generation;
            result.engine_id = OcrEngineId::Openai;
            result
        }
        Err(error) => failed(error),
    }
}

pub(crate) fn cancelled_result(generation: u64, engine_id: OcrEngineId) -> OcrResult {
    OcrResult {
        generation,
        text: String::new(),
        detected_languages: Vec::new(),
        engine_id,
        words: Vec::new(),
        error: Some(OcrError::Cancelled),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    struct CountingPort {
        calls: Arc<AtomicUsize>,
    }

    impl ScreenshotCapturePort for CountingPort {
        fn freeze_displays(&self) -> Result<Vec<DisplayFrame>, CaptureError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(vec![DisplayFrame {
                display_id: "display-a".to_string(),
                physical_origin: (0, 0),
                physical_size: (2, 2),
                scale_factor: 1.0,
                immutable_pixels: Arc::new(vec![0; 16]),
            }])
        }
    }

    #[test]
    fn capture_error_reason_covers_every_variant() {
        let cases: Vec<(CaptureError, &'static str)> = vec![
            (CaptureError::PermissionDenied, "permission_denied"),
            (CaptureError::NoDisplays, "no_displays"),
            (
                CaptureError::FrameMemoryExceeded {
                    actual: 2,
                    limit: 1,
                },
                "frame_memory_exceeded",
            ),
            (
                CaptureError::DisplayTopologyChanged("display-a".to_string()),
                "display_topology_changed",
            ),
            (CaptureError::SelectionTooSmall, "selection_too_small"),
            (CaptureError::Cancelled, "cancelled"),
            (
                CaptureError::ConcurrentSessionActive,
                "concurrent_session_active",
            ),
            (CaptureError::SessionNotFound(4), "session_not_found"),
            (CaptureError::InvalidFrameBuffer, "invalid_frame_buffer"),
            (
                CaptureError::CaptureFailed("boom".to_string()),
                "capture_failed",
            ),
            (CaptureError::UnsupportedPlatform, "unsupported_platform"),
        ];
        for (err, reason) in &cases {
            assert_eq!(capture_error_reason(err), *reason, "意外令牌：{err}");
            let converted = capture_app_error(err);
            assert_eq!(converted.code(), "screenshot_capture");
            let message = converted.to_string();
            assert!(
                message.starts_with(&format!("{reason}: ")),
                "文案应以令牌开头：{message}"
            );
            assert!(
                message.ends_with(&err.to_string()),
                "应保留可读说明：{message}"
            );
        }
    }

    #[test]
    fn capture_error_reason_of_returns_only_known_tokens() {
        // 任意一个已知令牌都能原样取回
        let err = capture_app_error(&CaptureError::ConcurrentSessionActive);
        assert_eq!(
            capture_error_reason_of(&err),
            Some("concurrent_session_active")
        );
        let err = capture_app_error(&CaptureError::NoDisplays);
        assert_eq!(capture_error_reason_of(&err), Some("no_displays"));

        // 其他错误码：不是截图会话错误
        assert_eq!(capture_error_reason_of(&AppError::internal("boom")), None);
        // 截图会话错误但令牌未知：不得误判
        let err = AppError::screenshot_capture("mystery_token: boom");
        assert_eq!(capture_error_reason_of(&err), None);
        // 令牌未带 ": " 分隔：不得误判
        let err = AppError::screenshot_capture("no_displays");
        assert_eq!(capture_error_reason_of(&err), None);
    }

    #[test]
    fn model_operations_are_per_mode_and_pre_cancelled_installs_do_no_io() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path().join("ocr");
        let shared = OcrShared::new(
            root.clone(),
            Arc::new(CountingPort {
                calls: Arc::new(AtomicUsize::new(0)),
            }),
        );
        let _fast = shared.model_ops(OcrMode::Fast).write().unwrap();
        assert!(shared.model_ops(OcrMode::Fast).try_read().is_err());
        assert!(shared.model_ops(OcrMode::Best).try_read().is_ok());
        assert!(shared.local_models_ready(OcrMode::Fast).is_err());
        assert!(!shared.local_models_ready(OcrMode::Best).unwrap());
        assert!(shared.remove_models(OcrMode::Fast).is_err());
        let busy = shared.install_models(OcrMode::Fast, Arc::new(|_, _| panic!("busy")));
        assert!(busy.unwrap_err().to_string().contains("稍后重试"));
        let cancelled = shared.recognize(
            11,
            vec![],
            OcrMode::Fast,
            OcrEngineId::Local,
            OcrLanguage::Auto,
            Arc::new(AtomicBool::new(true)),
        );
        assert_eq!(cancelled.error, Some(OcrError::Cancelled));
        let result = shared.install_models_cancellable(
            OcrMode::Fast,
            Arc::new(|_, _| panic!("unexpected download")),
            Arc::new(AtomicBool::new(true)),
        );
        assert!(result.unwrap_err().to_string().contains("取消"));
        assert!(!root.exists());
    }

    #[test]
    fn cancel_active_screenshot_releases_session_without_id() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let calls = Arc::new(AtomicUsize::new(0));
        let shared = OcrShared::new(
            dir.path().to_path_buf(),
            Arc::new(CountingPort {
                calls: Arc::clone(&calls),
            }),
        );
        assert!(
            !shared.cancel_active_screenshot(),
            "从未开启会话时应返回 false"
        );

        let begin = shared.begin_screenshot().expect("首次冻结应成功");
        assert!(shared.cancel_active_screenshot(), "应释放活动会话");
        assert!(
            !shared.cancel_screenshot(begin.session_id),
            "同一会话不得被释放两次"
        );
        assert!(
            !shared.cancel_active_screenshot(),
            "没有活动会话时应返回 false"
        );

        // 模拟孤儿会话：丢弃 begin 结果后，仅凭 cancel_active 也能解除单会话限制
        let _orphan = shared.begin_screenshot().expect("应能重新冻结");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(matches!(
            shared.begin_screenshot(),
            Err(CaptureError::ConcurrentSessionActive)
        ));
        assert_eq!(calls.load(Ordering::SeqCst), 2, "会话冲突时不得再次抓屏");
        assert!(shared.cancel_active_screenshot(), "孤儿会话应可释放");
        assert!(shared.begin_screenshot().is_ok(), "释放后应能再次冻结");
    }

    #[test]
    fn png_encoding_rejects_mismatched_buffers_and_keeps_pixels() {
        assert_eq!(
            encode_png(2, 2, &[0; 15]).expect_err("长度不符必须失败"),
            CaptureError::InvalidFrameBuffer
        );

        let marker = [0x12, 0x34, 0x56, 0xFF];
        let png = encode_png(2, 2, &marker.repeat(4)).expect("编码应成功");
        let decoded = image::load_from_memory(&png)
            .expect("PNG 应可解码")
            .to_rgba8();
        assert_eq!(decoded.get_pixel(1, 1).0, marker);
    }
}
