//! OCR 域运行时状态：截图 OCR 会话与结果窗载荷缓存。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use crate::models::OcrResultPayload;

/// OCR 域上下文（Task 27 聚合）。
pub struct OcrRuntime {
    /// 截图 OCR 的进行中会话（遮罩窗生命周期）。
    pub capture_session: Arc<Mutex<Option<crate::capture::CaptureSession>>>,
    /// 结果窗按 label 取用的载荷缓存。
    pub ocr_result_payloads: Arc<Mutex<HashMap<String, OcrResultPayload>>>,
    /// 截图会话代次：超时看门狗据此判断「还是不是自己那一场会话」。
    session_seq: Arc<std::sync::atomic::AtomicU64>,
}

impl Default for OcrRuntime {
    fn default() -> Self {
        Self {
            capture_session: Arc::new(Mutex::new(None)),
            ocr_result_payloads: Arc::new(Mutex::new(HashMap::new())),
            session_seq: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        }
    }
}

impl OcrRuntime {
    /// 分配一个会话代次（单调递增；每场截图会话一个，用于超时看门狗识别自己）。
    pub(crate) fn next_session_token(&self) -> u64 {
        self.session_seq
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            + 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_tokens_are_unique_and_increasing() {
        let runtime = OcrRuntime::default();
        let first = runtime.next_session_token();
        let second = runtime.next_session_token();
        assert!(second > first, "会话代次必须单调递增");
        let cloned = runtime.capture_session.clone();
        assert!(cloned.lock().unwrap().is_none(), "默认无进行中会话");
    }
}
