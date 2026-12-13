//! 二维码识别结果的进程内 LRU 缓存（镜像 `ocr::OcrResultCache` 的手写 VecDeque 风格）。

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};

use crate::models::ImageQrResult;

pub(crate) const QR_CACHE_CAPACITY: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct QrCacheKey {
    pub(crate) image_path: String,
    pub(crate) modified_ms: u128,
    pub(crate) file_len: u64,
}

pub(crate) struct QrResultCache {
    capacity: usize,
    entries: VecDeque<(QrCacheKey, ImageQrResult)>,
}

impl QrResultCache {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: VecDeque::with_capacity(capacity),
        }
    }

    pub(crate) fn get(&mut self, key: &QrCacheKey) -> Option<ImageQrResult> {
        let pos = self.entries.iter().position(|(k, _)| k == key)?;
        let (k, v) = self.entries.remove(pos)?;
        let cloned = v.clone();
        self.entries.push_back((k, v));
        Some(cloned)
    }

    /// 写入缓存；与 OCR 缓存不同，空结果同样缓存，避免对无二维码图片反复解码。
    pub(crate) fn insert(&mut self, key: QrCacheKey, result: ImageQrResult) {
        if self.capacity == 0 {
            return;
        }
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == &key) {
            self.entries.remove(pos);
        } else if self.entries.len() >= self.capacity {
            self.entries.pop_front();
        }
        self.entries.push_back((key, result));
    }
}

static QR_RESULT_CACHE: OnceLock<Mutex<QrResultCache>> = OnceLock::new();

fn global_cache() -> &'static Mutex<QrResultCache> {
    QR_RESULT_CACHE.get_or_init(|| Mutex::new(QrResultCache::new(QR_CACHE_CAPACITY)))
}

pub(super) fn lookup_cached_result(key: &QrCacheKey) -> Option<ImageQrResult> {
    let mut guard = global_cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.get(key)
}

pub(super) fn store_cached_result(key: QrCacheKey, result: &ImageQrResult) {
    let mut guard = global_cache().lock().unwrap_or_else(|e| e.into_inner());
    guard.insert(key, result.clone());
}

#[cfg(test)]
mod cache_tests {
    use super::{QrCacheKey, QrResultCache};
    use crate::models::{ImageQrResult, QrCodeItem, QrPayloadKind};

    fn make_key(name: &str) -> QrCacheKey {
        QrCacheKey {
            image_path: name.to_string(),
            modified_ms: 1_700_000_000_000,
            file_len: 1024,
        }
    }

    fn make_result(text: Option<&str>) -> ImageQrResult {
        let codes = match text {
            Some(t) => vec![QrCodeItem {
                raw_text: t.to_string(),
                kind: QrPayloadKind::Text,
                url_info: None,
                wifi_info: None,
                bounds: None,
            }],
            None => Vec::new(),
        };
        ImageQrResult {
            codes,
            duration_ms: 5,
        }
    }

    #[test]
    fn qr_result_cache_hits_and_promotes_lru_and_evicts_oldest() {
        let mut cache = QrResultCache::new(2);
        let k1 = make_key("a.png");
        let k2 = make_key("b.png");
        let k3 = make_key("c.png");

        cache.insert(k1.clone(), make_result(Some("first")));
        cache.insert(k2.clone(), make_result(Some("second")));

        // 命中 k1 应将其提升为最近使用，随后插入 k3 时淘汰 k2
        let hit = cache.get(&k1).expect("k1 should hit");
        assert_eq!(hit.codes[0].raw_text, "first");

        cache.insert(k3.clone(), make_result(Some("third")));
        assert!(cache.get(&k2).is_none(), "k2 should be evicted");
        assert!(cache.get(&k1).is_some(), "k1 should remain");
        assert!(cache.get(&k3).is_some(), "k3 should remain");
    }

    #[test]
    fn qr_result_cache_stores_empty_results() {
        let mut cache = QrResultCache::new(4);
        let k = make_key("no-qr.png");

        cache.insert(k.clone(), make_result(None));
        let hit = cache.get(&k).expect("empty result should be cached");
        assert!(hit.codes.is_empty());
    }
}
