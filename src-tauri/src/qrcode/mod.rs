//! 图片二维码识别领域模块：受限读图、分级预处理、rqrr 解码、去重排序、LRU 缓存与后台静默扫描。

mod cache;
mod parser;
mod preprocess;

use std::collections::HashSet;
use std::io::Cursor;
use std::path::Path;
use std::sync::OnceLock;
use std::time::{Instant, UNIX_EPOCH};

use image::GrayImage;
use tauri::Emitter;
use tokio::sync::Semaphore;

use crate::events::{ClipQrDetected, EVENT_CLIP_QR_DETECTED};
use crate::models::{ClipItem, ImageQrResult, QrBounds, QrCodeItem, QrPayloadKind};

pub(crate) use parser::validate_open_url;

/// 与 clipboard.rs 保持一致的解码安全上限，防止畸形大图导致内存耗尽。
const QR_MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const QR_MAX_DIMENSION: u32 = 32_768;
const QR_MAX_ALLOC_BYTES: u64 = 256 * 1024 * 1024;

/// 限制后台二维码扫描的最大并发度，连续截图时排队而不丢任务、不抢占全部 CPU。
const BACKGROUND_QR_SCAN_CONCURRENCY: usize = 2;

static BACKGROUND_QR_SEMAPHORE: OnceLock<Semaphore> = OnceLock::new();

fn background_qr_semaphore() -> &'static Semaphore {
    BACKGROUND_QR_SEMAPHORE.get_or_init(|| Semaphore::new(BACKGROUND_QR_SCAN_CONCURRENCY))
}

/// 捕获路径的 fire-and-forget 后台扫描入口：同步快速返回，绝不阻塞剪贴板监听线程。
/// 仅对落盘文件路径的图片条目生效；命中二维码时向前端广播 `EVENT_CLIP_QR_DETECTED`。
pub(crate) fn scan_captured_image_spawned(app: &tauri::AppHandle, clip: &ClipItem) {
    let Some(image_path) = extract_scannable_image_path(clip) else {
        return;
    };

    let app = app.clone();
    let clip_id = clip.id.clone();
    let image_path = image_path.to_string();

    tauri::async_runtime::spawn(async move {
        let Ok(_permit) = background_qr_semaphore().acquire().await else {
            return;
        };
        let Ok(Ok(result)) =
            tauri::async_runtime::spawn_blocking(move || detect_image_qr_codes(&image_path)).await
        else {
            return;
        };
        if let Some(payload) = build_qr_detected_payload(&clip_id, &result.codes) {
            let _ = app.emit(EVENT_CLIP_QR_DETECTED, payload);
        }
    });
}

fn extract_scannable_image_path(clip: &ClipItem) -> Option<&str> {
    if clip.clip_type != "image" {
        return None;
    }
    let trimmed = clip.text.trim();
    if trimmed.is_empty() {
        return None;
    }
    // 跳过旧版 data URL（无本地文件可读）
    if trimmed
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:"))
    {
        return None;
    }
    Some(trimmed)
}

fn build_qr_detected_payload(clip_id: &str, codes: &[QrCodeItem]) -> Option<ClipQrDetected> {
    let first = codes.first()?;
    let primary = codes
        .iter()
        .find(|item| item.kind == QrPayloadKind::Url)
        .unwrap_or(first);
    let primary_host = primary.url_info.as_ref().map(|info| info.host.clone());

    Some(ClipQrDetected {
        clip_id: clip_id.to_string(),
        count: codes.len() as u32,
        primary_kind: primary.kind,
        primary_text: primary.raw_text.clone(),
        primary_host,
    })
}

/// 识别本地图片文件中的二维码，优先命中进程内 LRU 缓存。
pub(crate) fn detect_image_qr_codes(image_path: &str) -> Result<ImageQrResult, String> {
    let path = Path::new(image_path);
    let metadata = std::fs::metadata(path).map_err(|e| format!("读取图片元信息失败: {e}"))?;
    let file_len = metadata.len();
    if file_len > QR_MAX_FILE_BYTES {
        return Err("图片文件超过 64MB 上限，已跳过二维码识别".to_string());
    }

    let modified_ms = metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis())
        .unwrap_or(0);

    let cache_key = cache::QrCacheKey {
        image_path: image_path.to_string(),
        modified_ms,
        file_len,
    };

    if let Some(cached) = cache::lookup_cached_result(&cache_key) {
        return Ok(cached);
    }

    let started = Instant::now();
    let bytes = std::fs::read(path).map_err(|e| format!("读取图片文件失败: {e}"))?;
    let gray = decode_limited_gray_image(&bytes)?;
    let codes = detect_qr_codes_in_gray(&gray);

    let result = ImageQrResult {
        codes,
        duration_ms: started.elapsed().as_millis() as u64,
    };

    cache::store_cached_result(cache_key, &result);
    Ok(result)
}

fn decode_limited_gray_image(bytes: &[u8]) -> Result<GrayImage, String> {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(QR_MAX_DIMENSION);
    limits.max_image_height = Some(QR_MAX_DIMENSION);
    limits.max_alloc = Some(QR_MAX_ALLOC_BYTES);

    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| format!("无法识别图片格式: {e}"))?;
    reader.limits(limits);

    let dynamic = reader
        .decode()
        .map_err(|e| format!("图片解码失败: {e}"))?;
    Ok(dynamic.to_luma8())
}

/// 分级预处理回退：原图 -> 尺寸归一化 -> 反色 -> 对比度拉伸（含拉伸后反色），任一阶段命中即返回。
pub(crate) fn detect_qr_codes_in_gray(original: &GrayImage) -> Vec<QrCodeItem> {
    let first_pass = run_rqrr_on_gray(original);
    if !first_pass.is_empty() {
        return dedupe_and_sort(first_pass);
    }

    let resized = preprocess::resize_for_detection(original);
    if let Some(ref scaled) = resized {
        let scaled_pass = run_rqrr_on_gray(scaled);
        if !scaled_pass.is_empty() {
            return dedupe_and_sort(scaled_pass);
        }
    }

    let base = resized.as_ref().unwrap_or(original);

    let inverted = preprocess::invert_luma(base);
    let inverted_pass = run_rqrr_on_gray(&inverted);
    if !inverted_pass.is_empty() {
        return dedupe_and_sort(inverted_pass);
    }

    if let Some(stretched) = preprocess::stretch_contrast(base) {
        let stretched_pass = run_rqrr_on_gray(&stretched);
        if !stretched_pass.is_empty() {
            return dedupe_and_sort(stretched_pass);
        }

        let stretched_inverted = preprocess::invert_luma(&stretched);
        let stretched_inverted_pass = run_rqrr_on_gray(&stretched_inverted);
        if !stretched_inverted_pass.is_empty() {
            return dedupe_and_sort(stretched_inverted_pass);
        }
    }

    Vec::new()
}

fn run_rqrr_on_gray(gray: &GrayImage) -> Vec<QrCodeItem> {
    let width = gray.width() as usize;
    let height = gray.height() as usize;
    if width == 0 || height == 0 {
        return Vec::new();
    }

    let raw = gray.as_raw();
    let mut prepared =
        rqrr::PreparedImage::prepare_from_greyscale(width, height, |x, y| raw[y * width + x]);
    let grids = prepared.detect_grids();

    let mut items = Vec::new();
    for grid in grids {
        if let Ok((_meta, content)) = grid.decode() {
            // 缩放保持宽高比，归一化到当前预处理图 [0, 1] 等价于原图归一化坐标
            let bounds = bounds_from_points(&grid.bounds, width, height);
            items.push(parser::parse_qr_code(content, Some(bounds)));
        }
    }
    items
}

fn bounds_from_points(points: &[rqrr::Point; 4], width: usize, height: usize) -> QrBounds {
    let w = width as f64;
    let h = height as f64;

    let min_x = points.iter().map(|p| p.x).min().unwrap_or(0) as f64 / w;
    let max_x = points.iter().map(|p| p.x).max().unwrap_or(0) as f64 / w;
    let min_y = points.iter().map(|p| p.y).min().unwrap_or(0) as f64 / h;
    let max_y = points.iter().map(|p| p.y).max().unwrap_or(0) as f64 / h;

    let left = min_x.clamp(0.0, 1.0);
    let top = min_y.clamp(0.0, 1.0);
    let right = max_x.clamp(left, 1.0);
    let bottom = max_y.clamp(top, 1.0);

    QrBounds {
        left,
        top,
        width: right - left,
        height: bottom - top,
    }
}

fn dedupe_and_sort(items: Vec<QrCodeItem>) -> Vec<QrCodeItem> {
    let mut seen = HashSet::new();
    let mut unique: Vec<QrCodeItem> = items
        .into_iter()
        .filter(|item| seen.insert(item.raw_text.clone()))
        .collect();

    // 按 5% 高度分带从上到下、同带内从左到右排序，保证严格弱序
    unique.sort_by(|a, b| {
        let (a_band, a_left) = match &a.bounds {
            Some(bounds) => ((bounds.top * 20.0).round() as i32, bounds.left),
            None => (i32::MAX, f64::INFINITY),
        };
        let (b_band, b_left) = match &b.bounds {
            Some(bounds) => ((bounds.top * 20.0).round() as i32, bounds.left),
            None => (i32::MAX, f64::INFINITY),
        };
        a_band.cmp(&b_band).then_with(|| a_left.total_cmp(&b_left))
    });

    unique
}

#[cfg(test)]
mod qrcode_tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use image::{GrayImage, Luma};
    use qrcode::{Color, QrCode};

    use super::{
        build_qr_detected_payload, detect_image_qr_codes, detect_qr_codes_in_gray,
        extract_scannable_image_path,
    };
    use crate::models::{ClipItem, QrCodeItem, QrPayloadKind, QrUrlInfo};

    fn make_clip(clip_type: &str, text: &str) -> ClipItem {
        ClipItem {
            id: "clip-1".to_string(),
            clip_type: clip_type.to_string(),
            content_hash: "hash-1".to_string(),
            display_name: None,
            preview_text: String::new(),
            text: text.to_string(),
            source_app: None,
            last_captured_at: "2026-01-01T00:00:00Z".to_string(),
            favorite_count: 0,
            is_pinned: false,
        }
    }

    fn render_qr_gray(content: &str, module_px: u32, margin_modules: u32, inverted: bool) -> GrayImage {
        let code = QrCode::new(content.as_bytes()).expect("encode qr");
        let side = code.width() as u32;
        let colors = code.to_colors();
        let total_modules = side + margin_modules * 2;
        let img_size = total_modules * module_px;

        let (dark_val, light_val) = if inverted { (255u8, 0u8) } else { (0u8, 255u8) };
        let mut img = GrayImage::from_pixel(img_size, img_size, Luma([light_val]));

        for y in 0..side {
            for x in 0..side {
                let is_dark = matches!(colors[(y * side + x) as usize], Color::Dark);
                if is_dark {
                    let px_x = (x + margin_modules) * module_px;
                    let px_y = (y + margin_modules) * module_px;
                    for dy in 0..module_px {
                        for dx in 0..module_px {
                            img.put_pixel(px_x + dx, px_y + dy, Luma([dark_val]));
                        }
                    }
                }
            }
        }
        img
    }

    fn paste_gray(canvas: &mut GrayImage, patch: &GrayImage, offset_x: u32, offset_y: u32) {
        for y in 0..patch.height() {
            for x in 0..patch.width() {
                let p = *patch.get_pixel(x, y);
                canvas.put_pixel(offset_x + x, offset_y + y, p);
            }
        }
    }

    #[test]
    fn decodes_standard_qr_code() {
        let img = render_qr_gray("https://example.com/download/app.apk", 6, 4, false);
        let items = detect_qr_codes_in_gray(&img);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kind, QrPayloadKind::Url);
        assert_eq!(items[0].raw_text, "https://example.com/download/app.apk");
        assert!(items[0].bounds.is_some());
    }

    #[test]
    fn decodes_inverted_white_on_black_qr_code() {
        let img = render_qr_gray("https://dark.example.com/release", 6, 4, true);
        let items = detect_qr_codes_in_gray(&img);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].raw_text, "https://dark.example.com/release");
    }

    #[test]
    fn decodes_qr_code_from_large_poster_and_maps_bounds() {
        let mut canvas = GrayImage::from_pixel(2200, 2200, Luma([255]));
        let qr = render_qr_gray("https://poster.example.com/app.apk", 8, 4, false);
        paste_gray(&mut canvas, &qr, 1500, 1500);

        let items = detect_qr_codes_in_gray(&canvas);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].raw_text, "https://poster.example.com/app.apk");

        let bounds = items[0].bounds.as_ref().expect("bounds expected");
        assert!(bounds.left > 0.65 && bounds.left < 0.80, "left={}", bounds.left);
        assert!(bounds.top > 0.65 && bounds.top < 0.80, "top={}", bounds.top);
    }

    #[test]
    fn decodes_multiple_qr_codes_sorted_by_position() {
        let mut canvas = GrayImage::from_pixel(900, 900, Luma([255]));
        let qr_top_right = render_qr_gray("https://example.com/second", 5, 4, false);
        let qr_top_left = render_qr_gray("https://example.com/first", 5, 4, false);
        let qr_bottom = render_qr_gray("https://example.com/third", 5, 4, false);

        paste_gray(&mut canvas, &qr_top_right, 520, 60);
        paste_gray(&mut canvas, &qr_top_left, 60, 60);
        paste_gray(&mut canvas, &qr_bottom, 280, 520);

        let items = detect_qr_codes_in_gray(&canvas);
        assert_eq!(items.len(), 3);
        let urls: Vec<&str> = items.iter().map(|i| i.raw_text.as_str()).collect();
        assert_eq!(
            urls,
            vec![
                "https://example.com/first",
                "https://example.com/second",
                "https://example.com/third",
            ]
        );
    }

    #[test]
    fn returns_empty_for_plain_image_without_qr() {
        let plain = GrayImage::from_pixel(400, 300, Luma([240]));
        let items = detect_qr_codes_in_gray(&plain);
        assert!(items.is_empty());
    }

    #[test]
    fn detects_qr_code_from_temp_png_file_and_hits_cache() {
        let img = render_qr_gray("https://file.example.com/pkg.apk", 6, 4, false);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let temp_path = std::env::temp_dir().join(format!(
            "ipaste_qr_test_{}_{}.png",
            std::process::id(),
            stamp
        ));

        img.save(&temp_path).expect("write temp png");
        let path_str = temp_path.to_string_lossy().to_string();

        let first = detect_image_qr_codes(&path_str).expect("first decode");
        let second = detect_image_qr_codes(&path_str).expect("cached decode");

        let _ = std::fs::remove_file(&temp_path);

        assert_eq!(first.codes.len(), 1);
        assert_eq!(first.codes[0].raw_text, "https://file.example.com/pkg.apk");
        assert_eq!(second.codes, first.codes);
    }

    #[test]
    fn extract_scannable_image_path_filters_non_image_and_data_url() {
        assert_eq!(
            extract_scannable_image_path(&make_clip("image", "C:/app/clip-images/abc.png")),
            Some("C:/app/clip-images/abc.png"),
            "落盘图片路径应允许后台扫描"
        );
        assert_eq!(
            extract_scannable_image_path(&make_clip("text", "C:/app/clip-images/abc.png")),
            None,
            "非图片条目不应扫描"
        );
        assert_eq!(
            extract_scannable_image_path(&make_clip("image", "data:image/png;base64,AAAA")),
            None,
            "data URL 无本地文件不应扫描"
        );
        assert_eq!(
            extract_scannable_image_path(&make_clip("image", "   ")),
            None,
            "空路径不应扫描"
        );
    }

    #[test]
    fn build_qr_detected_payload_prefers_first_url_and_handles_fallback() {
        assert!(
            build_qr_detected_payload("clip-1", &[]).is_none(),
            "空结果不应构造广播 payload"
        );

        let text_item = QrCodeItem {
            raw_text: "hello".to_string(),
            kind: QrPayloadKind::Text,
            url_info: None,
            wifi_info: None,
            bounds: None,
        };
        let url_item = QrCodeItem {
            raw_text: "https://cdn.example.com/app.apk".to_string(),
            kind: QrPayloadKind::Url,
            url_info: Some(QrUrlInfo {
                normalized_url: "https://cdn.example.com/app.apk".to_string(),
                scheme: "https".to_string(),
                host: "cdn.example.com".to_string(),
                file_name: Some("app.apk".to_string()),
                warnings: Vec::new(),
            }),
            wifi_info: None,
            bounds: None,
        };

        let mixed = build_qr_detected_payload("clip-1", &[text_item.clone(), url_item])
            .expect("应构造 payload");
        assert_eq!(mixed.clip_id, "clip-1");
        assert_eq!(mixed.count, 2);
        assert_eq!(mixed.primary_kind, QrPayloadKind::Url);
        assert_eq!(mixed.primary_text, "https://cdn.example.com/app.apk");
        assert_eq!(mixed.primary_host.as_deref(), Some("cdn.example.com"));

        let text_only =
            build_qr_detected_payload("clip-2", &[text_item]).expect("纯文本也应构造 payload");
        assert_eq!(text_only.count, 1);
        assert_eq!(text_only.primary_kind, QrPayloadKind::Text);
        assert_eq!(text_only.primary_text, "hello");
        assert_eq!(text_only.primary_host, None);
    }
}
