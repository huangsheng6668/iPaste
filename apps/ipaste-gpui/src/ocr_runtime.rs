//! OCR 运行时共享状态：截图会话、本地模型管理（安装/删除/状态）与本地引擎识别。
//!
//! 设计约束：
//! - 同一时刻只允许一个截图会话；`begin_screenshot` 持会话锁期间完成整屏冻结，
//!   `crop_screenshot` 取到裁剪像素后立即释放会话（失败不释放，可换选区重试）；
//! - 每种 `OcrMode` 常驻一个 `PaddleEngine`（引擎自带模型权重与空闲卸载线程），绝不按请求重建；
//! - 模型安装/删除由单把互斥锁全程串行化：两种模式共享 staging 目录，并发会互相删文件；
//! - 这里所有方法都是阻塞调用（抓屏、PNG 编码、推理、HTTPS 下载），只能经
//!   `UiTask::spawn_blocking` 在独立线程上执行，绝不在核心 worker 或 GPUI 主线程运行；
//! - 错误与事件绝不携带图片字节、识别正文或凭据。

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
use ipaste_core::error::AppError;
use ipaste_core::model::OcrMode;
use ipaste_ocr::installer::source::{
    install_paddle_models, manifest_sources, paddle_model_status, remove_paddle_models,
    HttpFetcher, OcrModelStatus,
};
use ipaste_ocr::installer::InstalledModel;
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
    /// 模型安装/删除串行化锁：整个操作期间（含网络下载）持续持有。
    model_ops: Mutex<()>,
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
            model_ops: Mutex::new(()),
            #[cfg(target_os = "windows")]
            engines: Mutex::new(HashMap::new()),
        }
    }

    /// 冻结全部显示器并开启一个截图会话；已有会话时拒绝且不再抓屏。
    pub fn begin_screenshot(&self) -> Result<ScreenshotBegin, CaptureError> {
        // 持锁冻结：保证「判断无会话 → 抓屏 → 登记会话」对并发 begin 原子
        let mut coordinator = self.lock_sessions()?;
        let session_id = coordinator.begin_session()?;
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

    /// 查询单个模式的模型安装状态（逐文件比对大小与 SHA-256，属阻塞文件 I/O）。
    pub fn model_status(&self, mode: OcrMode) -> OcrModelStatus {
        paddle_model_status(&self.ocr_root, mode)
    }

    /// 下载并安装单个模式的模型：清单源为运行时 R2 地址（可选）加 GitHub 兜底。
    pub fn install_models(
        &self,
        mode: OcrMode,
        on_progress: Arc<dyn Fn(u64, u64) + Send + Sync>,
    ) -> Result<InstalledModel, AppError> {
        // 全程持有：两种模式的安装共享 staging 目录，并发会互相删除对方的临时文件
        let _serialized = self.lock_model_ops()?;
        let http = HttpFetcher::new(MODEL_CONNECT_TIMEOUT, MODEL_REQUEST_TIMEOUT, on_progress)
            .map_err(|error| AppError::internal(format!("创建模型下载器失败：{error}")))?;
        let sources = manifest_sources(&env_ipaste_ocr_r2_base_urls(), mode);
        install_paddle_models(
            &self.ocr_root,
            mode,
            &sources,
            &|url| http.fetch_manifest(url, mode),
            &http,
        )
        .map_err(|error| AppError::internal(format!("安装 OCR 模型失败：{error}")))
    }

    /// 删除单个模式的模型目录（含清单缓存）；目录不存在视为已删除。
    /// 先丢弃该模式的引擎缓存，再删目录，避免引擎持有已删除文件的模型权重。
    pub fn remove_models(&self, mode: OcrMode) -> Result<(), AppError> {
        let _serialized = self.lock_model_ops()?;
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

    fn lock_model_ops(&self) -> Result<MutexGuard<'_, ()>, AppError> {
        self.model_ops
            .lock()
            .map_err(|_| AppError::internal("模型管理锁中毒"))
    }

    #[cfg(target_os = "windows")]
    fn lock_engines(&self) -> MutexGuard<'_, HashMap<&'static str, Arc<PaddleEngine>>> {
        self.engines
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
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

#[cfg(test)]
mod tests {
    use super::*;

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
