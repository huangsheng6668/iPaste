//! Windows 本地 PaddleOCR 推理引擎（MNN 进程内后端），实现 `OcrEnginePort`。
//! 模型权重由 `IdleCache` 持有：命中复用同一实例，空闲 `PADDLE_IDLE_SHUTDOWN` 后由巡检线程释放。
//! 本切片只走非 Manga 检测参数（Manga 引擎另有独立计划）。

use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Once};
use std::thread;
use std::time::{Duration, Instant};

use image::imageops::FilterType;
use ipaste_core::model::OcrMode;
use ocr_rs::{OcrEngineConfig, RecognizeOptions, RotatedTextMode};

use crate::dispatch::OcrEnginePort;
use crate::engine::idle_cache::IdleCache;
use crate::engine::paddle_lines::{
    compute_resize_scale, paddle_lines_to_words, scale_paddle_lines, sort_paddle_lines, PaddleLine,
    PADDLE_MAX_SIDE,
};
use crate::engine::paths::{paddle_model_paths_under, paddle_models_installed};
use crate::installer::{validate_image_source, ImageLimits};
use crate::types::{OcrEngineId, OcrError, OcrRequest, OcrResult};

/// 空闲多久后主动释放 MNN 引擎模型权重。
pub const PADDLE_IDLE_SHUTDOWN: Duration = Duration::from_secs(5 * 60);

/// 空闲巡检间隔：卸载线程每 30 秒检查一次是否闲置超时。
const PADDLE_IDLE_POLL_INTERVAL: Duration = Duration::from_secs(30);

/// 非 Manga 路径的纵向文本候选长宽比阈值。
const PADDLE_VERTICAL_ASPECT_RATIO: f32 = 1.3;

/// 进程内 PaddleOCR 引擎：固定一个 OCR 模式（fast/best），权重按需加载、空闲卸载。
pub struct PaddleEngine {
    ocr_root: PathBuf,
    mode: OcrMode,
    cache: Arc<IdleCache<ocr_rs::OcrEngine>>,
    /// 首次需要引擎时才启动卸载线程（构造无副作用，测试可直接建实例）。
    idle_thread: Once,
    /// 引擎被丢弃时置假，卸载线程随之退出（避免每次换模式泄漏一条常驻线程）。
    idle_thread_alive: Arc<AtomicBool>,
}

impl PaddleEngine {
    pub fn new(ocr_root: PathBuf, mode: OcrMode) -> Self {
        Self {
            ocr_root,
            mode,
            cache: Arc::new(IdleCache::new(PADDLE_IDLE_SHUTDOWN)),
            idle_thread: Once::new(),
            idle_thread_alive: Arc::new(AtomicBool::new(true)),
        }
    }

    /// 取当前模式的推理引擎：先确保卸载线程在跑，再交给 `IdleCache` 复用或构建。
    fn acquire_engine(&self) -> Result<Arc<ocr_rs::OcrEngine>, OcrError> {
        self.ensure_idle_thread();
        let paths = paddle_model_paths_under(&self.ocr_root, self.mode)
            .map_err(|error| OcrError::EngineFailed(error.to_string()))?;
        self.cache.get_or_insert_with(|| {
            ocr_rs::OcrEngine::new(
                &paths.det,
                &paths.rec,
                &paths.charset,
                Some(OcrEngineConfig::default()),
            )
            .map(Arc::new)
            .map_err(|error| OcrError::EngineFailed(format!("初始化 PaddleOCR 引擎失败：{error}")))
        })
    }

    /// 启动分离的空闲巡检线程（整条生命周期只启动一次）。
    fn ensure_idle_thread(&self) {
        self.idle_thread.call_once(|| {
            let cache = Arc::clone(&self.cache);
            let alive = Arc::clone(&self.idle_thread_alive);
            // 分离线程：不保留 JoinHandle，靠存活标志退出
            thread::spawn(move || {
                while alive.load(Ordering::SeqCst) {
                    thread::sleep(PADDLE_IDLE_POLL_INTERVAL);
                    if !alive.load(Ordering::SeqCst) {
                        break;
                    }
                    cache.unload_if_idle(Instant::now());
                }
            });
        });
    }

    fn recognize_options(&self) -> RecognizeOptions {
        // fast：单趟检测；best：额外在旋转图上检测，找回漏检的竖排区域
        let rotated_text_mode = match self.mode {
            OcrMode::Fast => RotatedTextMode::Disabled,
            OcrMode::Best => RotatedTextMode::Robust,
        };
        RecognizeOptions::new()
            .with_rotated_text_mode(rotated_text_mode)
            .with_vertical_aspect_ratio(PADDLE_VERTICAL_ASPECT_RATIO)
    }
}

impl OcrEnginePort for PaddleEngine {
    fn recognize(
        &self,
        request: &OcrRequest,
        cancel_flag: &AtomicBool,
    ) -> Result<OcrResult, OcrError> {
        let check_cancelled = || {
            if cancel_flag.load(Ordering::Acquire) {
                Err(OcrError::Cancelled)
            } else {
                Ok(())
            }
        };
        check_cancelled()?;
        let installed = paddle_models_installed(&self.ocr_root, self.mode);
        check_cancelled()?;
        if !installed {
            return Err(OcrError::ModelNotInstalled);
        }

        let validated = validate_image_source(
            request.source.clone(),
            std::slice::from_ref(&self.ocr_root),
            1.0,
            ImageLimits::default(),
        )?;
        check_cancelled()?;
        let decoded =
            image::load_from_memory(&validated.bytes).map_err(|_| OcrError::InvalidImageFormat)?;
        check_cancelled()?;
        let (width, height) = (decoded.width(), decoded.height());

        // 超长边先等比缩到 PADDLE_MAX_SIDE 内推理，识别后按倒数系数把行框还原到原图坐标
        let resize_plan = compute_resize_scale(width, height, PADDLE_MAX_SIDE);
        let working_image = match resize_plan {
            Some((new_width, new_height, _)) => {
                Cow::Owned(decoded.resize_exact(new_width, new_height, FilterType::Triangle))
            }
            None => Cow::Borrowed(&decoded),
        };

        // 输入全部校验并解码通过后才加载模型权重：非法输入不付 MNN 加载代价
        check_cancelled()?;
        let engine = self.acquire_engine()?;
        check_cancelled()?;

        let items = engine.recognize_with_options(&working_image, &self.recognize_options());
        check_cancelled()?;
        let items = items
            .map_err(|error| OcrError::EngineFailed(format!("PaddleOCR 识别失败：{error}")))?;

        let mut lines: Vec<PaddleLine> = items
            .iter()
            .map(|item| PaddleLine {
                text: item.text.clone(),
                confidence: item.confidence as f64,
                left: item.bbox.rect.left() as f64,
                top: item.bbox.rect.top() as f64,
                width: item.bbox.rect.width() as f64,
                height: item.bbox.rect.height() as f64,
            })
            .collect();
        if let Some((_, _, inverse_scale)) = resize_plan {
            scale_paddle_lines(&mut lines, inverse_scale);
        }

        let lines = sort_paddle_lines(lines, false);
        let words = paddle_lines_to_words(&lines, width, height);
        let text = lines
            .iter()
            .map(|line| line.text.trim())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n");

        check_cancelled()?;
        Ok(OcrResult {
            generation: request.generation,
            text,
            detected_languages: vec!["zh-Hans+en".to_string()],
            engine_id: OcrEngineId::Local,
            words,
            error: None,
        })
    }
}

impl Drop for PaddleEngine {
    fn drop(&mut self) {
        self.idle_thread_alive.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use ipaste_core::model::OcrMode;

    use super::*;
    use crate::types::{OcrLanguage, OcrSource};

    #[test]
    fn recognize_without_models_reports_not_installed() {
        let root = tempfile::tempdir().unwrap();
        let engine = PaddleEngine::new(root.path().to_path_buf(), OcrMode::Fast);
        let request = OcrRequest {
            generation: 1,
            source: OcrSource::OwnedImageBytes {
                bytes: vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A],
                mime: "image/png".to_string(),
            },
            engine: OcrEngineId::Local,
            language: OcrLanguage::Auto,
        };

        let error = engine
            .recognize(&request, &AtomicBool::new(false))
            .unwrap_err();
        assert_eq!(error, OcrError::ModelNotInstalled);
        assert_eq!(
            engine
                .recognize(&request, &AtomicBool::new(true))
                .unwrap_err(),
            OcrError::Cancelled
        );
    }
}
