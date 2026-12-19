//! OCR 显式引擎调度、世代门控与幂等取消（不依赖 GPUI/Tauri，本地失败绝不回退云端）。

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::types::{OcrEngineId, OcrError, OcrProgressEvent, OcrRequest, OcrResult};

/// sidecar 单行 JSON 响应最大字节数（防恶意/失控输出造成内存膨胀）。
pub const MAX_SIDECAR_LINE_BYTES: usize = 256 * 1024;

/// 可注入的 OCR 引擎执行端口（本地/Manga/OpenAI 各自实现，测试可注入假端口）。
pub trait OcrEnginePort: Send + Sync {
    fn recognize(
        &self,
        request: &OcrRequest,
        cancel_flag: &AtomicBool,
    ) -> Result<OcrResult, OcrError>;
}

/// 幂等取消句柄：取消后即使底层推理无法立刻中断，发布阶段也会丢弃结果。
#[derive(Debug, Clone)]
pub struct OcrJob {
    generation: u64,
    cancelled: Arc<AtomicBool>,
}

impl OcrJob {
    pub fn new(generation: u64) -> Self {
        Self {
            generation,
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// 幂等取消：多次调用安全无副作用。
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub(crate) fn flag(&self) -> &AtomicBool {
        &self.cancelled
    }
}

/// 世代与窗口状态门控：丢弃乱序、已取消或已关闭窗口的 OCR 结果与进度事件。
#[derive(Debug, Default)]
pub struct GenerationGate {
    current_generation: AtomicU64,
    window_open: AtomicBool,
}

impl GenerationGate {
    pub fn new(window_open: bool) -> Self {
        Self {
            current_generation: AtomicU64::new(0),
            window_open: AtomicBool::new(window_open),
        }
    }

    pub fn next_generation(&self) -> u64 {
        self.current_generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn current_generation(&self) -> u64 {
        self.current_generation.load(Ordering::SeqCst)
    }

    pub fn set_window_open(&self, open: bool) {
        self.window_open.store(open, Ordering::SeqCst);
    }

    pub fn should_publish_result(&self, result: &OcrResult, job: &OcrJob) -> bool {
        if !self.window_open.load(Ordering::SeqCst) {
            return false;
        }
        if job.is_cancelled() {
            return false;
        }
        result.generation == self.current_generation.load(Ordering::SeqCst)
            && result.generation == job.generation()
    }

    pub fn should_publish_progress(&self, event: &OcrProgressEvent) -> bool {
        self.window_open.load(Ordering::SeqCst)
            && event.generation == self.current_generation.load(Ordering::SeqCst)
    }
}

/// 显式 OCR 调度服务：严格按 `request.engine` 分发，本地失败永不静默切向云端。
pub struct OcrService {
    local: Arc<dyn OcrEnginePort>,
    manga: Option<Arc<dyn OcrEnginePort>>,
    cloud: Option<Arc<dyn OcrEnginePort>>,
    gate: Arc<GenerationGate>,
}

impl OcrService {
    pub fn new(
        local: Arc<dyn OcrEnginePort>,
        manga: Option<Arc<dyn OcrEnginePort>>,
        cloud: Option<Arc<dyn OcrEnginePort>>,
    ) -> Self {
        Self {
            local,
            manga,
            cloud,
            gate: Arc::new(GenerationGate::new(true)),
        }
    }

    pub fn gate(&self) -> Arc<GenerationGate> {
        Arc::clone(&self.gate)
    }

    /// 创建新世代任务并同步执行（供上层在后台 worker / `UiTask` 中驱动）。
    pub fn prepare_job(&self) -> OcrJob {
        OcrJob::new(self.gate.next_generation())
    }

    /// 按显式引擎执行识别，并通过世代与取消门控决定是否发布结果。
    /// 返回 `Ok(None)` 表示结果因取消、过期或窗口关闭被丢弃。
    pub fn execute_with_job(
        &self,
        request: &OcrRequest,
        job: &OcrJob,
    ) -> Result<Option<OcrResult>, OcrError> {
        if request.source.is_empty() {
            return Err(OcrError::EmptySource);
        }
        if job.is_cancelled() {
            return Ok(None);
        }

        let port: &dyn OcrEnginePort = match request.engine {
            OcrEngineId::Local => self.local.as_ref(),
            OcrEngineId::Manga => self
                .manga
                .as_deref()
                .ok_or_else(|| OcrError::UnsupportedEngine("manga".to_string()))?,
            OcrEngineId::Openai => self
                .cloud
                .as_deref()
                .ok_or_else(|| OcrError::UnsupportedEngine("openai".to_string()))?,
        };

        // 严格不变式：本地/Manga 引擎失败直接返回错误，绝不回退到 cloud。
        let mut result = port.recognize(request, job.flag())?;
        result.generation = request.generation;

        if self.gate.should_publish_result(&result, job) {
            Ok(Some(result))
        } else {
            Ok(None)
        }
    }
}

/// mOCR 独立 sidecar 的有界 JSON-Lines 响应协议。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidecarResponse {
    pub ok: bool,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

pub fn parse_sidecar_response_line(
    line: &str,
    max_bytes: usize,
) -> Result<SidecarResponse, OcrError> {
    let limit = max_bytes.min(MAX_SIDECAR_LINE_BYTES);
    if line.len() > limit {
        return Err(OcrError::OversizedPayload {
            actual: line.len(),
            limit,
        });
    }
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Err(OcrError::EngineFailed("sidecar 返回空行".to_string()));
    }
    serde_json::from_str::<SidecarResponse>(trimmed)
        .map_err(|_| OcrError::EngineFailed("sidecar 响应 JSON 格式非法".to_string()))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::*;
    use crate::types::{OcrLanguage, OcrSource, OcrTargetMatrix};

    struct FakeEngine {
        id: OcrEngineId,
        calls: Arc<AtomicUsize>,
        fail: bool,
        text: &'static str,
    }

    impl OcrEnginePort for FakeEngine {
        fn recognize(
            &self,
            request: &OcrRequest,
            cancel_flag: &AtomicBool,
        ) -> Result<OcrResult, OcrError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if cancel_flag.load(Ordering::SeqCst) {
                return Err(OcrError::Cancelled);
            }
            if self.fail {
                return Err(OcrError::EngineFailed("mock failure".to_string()));
            }
            Ok(OcrResult {
                generation: request.generation,
                text: self.text.to_string(),
                detected_languages: vec![request.language.as_code().to_string()],
                engine_id: self.id,
                words: Vec::new(),
                error: None,
            })
        }
    }

    fn sample_source() -> OcrSource {
        OcrSource::OwnedImageBytes {
            bytes: vec![0x89, b'P', b'N', b'G'],
            mime: "image/png".to_string(),
        }
    }

    #[test]
    fn cancelled_job_never_publishes_result() {
        let calls = Arc::new(AtomicUsize::new(0));
        let local = Arc::new(FakeEngine {
            id: OcrEngineId::Local,
            calls: Arc::clone(&calls),
            fail: false,
            text: "recognized",
        });
        let service = OcrService::new(local, None, None);
        let job = service.prepare_job();
        // 幂等取消两次
        job.cancel();
        job.cancel();

        let req = OcrRequest {
            generation: job.generation(),
            source: sample_source(),
            engine: OcrEngineId::Local,
            language: OcrLanguage::Auto,
        };
        let published = service.execute_with_job(&req, &job).unwrap();
        assert!(published.is_none());
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn out_of_order_generation_is_discarded() {
        let calls = Arc::new(AtomicUsize::new(0));
        let local = Arc::new(FakeEngine {
            id: OcrEngineId::Local,
            calls,
            fail: false,
            text: "stale text",
        });
        let service = OcrService::new(local, None, None);
        let job1 = service.prepare_job();
        let _job2 = service.prepare_job(); // 世代推进到 2

        let req1 = OcrRequest {
            generation: job1.generation(),
            source: sample_source(),
            engine: OcrEngineId::Local,
            language: OcrLanguage::En,
        };
        let published = service.execute_with_job(&req1, &job1).unwrap();
        assert!(published.is_none(), "旧世代结果必须被丢弃");
    }

    #[test]
    fn local_failure_never_uses_cloud_engine() {
        let local_calls = Arc::new(AtomicUsize::new(0));
        let cloud_calls = Arc::new(AtomicUsize::new(0));
        let local = Arc::new(FakeEngine {
            id: OcrEngineId::Local,
            calls: Arc::clone(&local_calls),
            fail: true,
            text: "",
        });
        let cloud = Arc::new(FakeEngine {
            id: OcrEngineId::Openai,
            calls: Arc::clone(&cloud_calls),
            fail: false,
            text: "cloud text",
        });
        let service = OcrService::new(local, None, Some(cloud));
        let job = service.prepare_job();
        let req = OcrRequest {
            generation: job.generation(),
            source: sample_source(),
            engine: OcrEngineId::Local,
            language: OcrLanguage::ZhHans,
        };
        let err = service.execute_with_job(&req, &job).unwrap_err();
        assert!(matches!(err, OcrError::EngineFailed(_)));
        assert_eq!(local_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            cloud_calls.load(Ordering::SeqCst),
            0,
            "本地失败绝不得回退云端"
        );
    }

    #[test]
    fn empty_source_is_rejected() {
        let calls = Arc::new(AtomicUsize::new(0));
        let local = Arc::new(FakeEngine {
            id: OcrEngineId::Local,
            calls: Arc::clone(&calls),
            fail: false,
            text: "ok",
        });
        let service = OcrService::new(local, None, None);
        let job = service.prepare_job();
        let req = OcrRequest {
            generation: job.generation(),
            source: OcrSource::OwnedImageBytes {
                bytes: Vec::new(),
                mime: "image/png".to_string(),
            },
            engine: OcrEngineId::Local,
            language: OcrLanguage::Auto,
        };
        let err = service.execute_with_job(&req, &job).unwrap_err();
        assert_eq!(err, OcrError::EmptySource);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn progress_gate_drops_stale_or_closed_window_events() {
        let gate = GenerationGate::new(true);
        let g1 = gate.next_generation();
        let g2 = gate.next_generation();
        assert!(!gate.should_publish_progress(&OcrProgressEvent {
            operation_id: 1,
            generation: g1,
            stage: "downloading".to_string(),
            downloaded_bytes: 10,
            total_bytes: 100,
        }));
        assert!(gate.should_publish_progress(&OcrProgressEvent {
            operation_id: 2,
            generation: g2,
            stage: "downloading".to_string(),
            downloaded_bytes: 50,
            total_bytes: 100,
        }));
        gate.set_window_open(false);
        assert!(!gate.should_publish_progress(&OcrProgressEvent {
            operation_id: 2,
            generation: g2,
            stage: "downloading".to_string(),
            downloaded_bytes: 100,
            total_bytes: 100,
        }));
    }

    #[test]
    fn sidecar_parser_rejects_oversized_and_malformed_lines() {
        let huge = "x".repeat(1024);
        assert!(matches!(
            parse_sidecar_response_line(&huge, 512),
            Err(OcrError::OversizedPayload { .. })
        ));
        assert!(matches!(
            parse_sidecar_response_line("{not json", 512),
            Err(OcrError::EngineFailed(_))
        ));
        let ok = parse_sidecar_response_line(r#"{"ok":true,"text":"漫画"}"#, 512).unwrap();
        assert!(ok.ok);
        assert_eq!(ok.text.as_deref(), Some("漫画"));
    }

    #[test]
    fn target_matrix_disallows_mocr_onnx_on_intel_mac() {
        assert!(OcrTargetMatrix::supports_mocr_onnx("windows", "x86_64"));
        assert!(OcrTargetMatrix::supports_mocr_onnx("macos", "aarch64"));
        assert!(!OcrTargetMatrix::supports_mocr_onnx("macos", "x86_64"));
        assert!(OcrTargetMatrix::supports_local_vision("macos"));
        assert_eq!(
            OcrTargetMatrix::mocr_sidecar_triple("macos", "x86_64"),
            None
        );
    }
}
