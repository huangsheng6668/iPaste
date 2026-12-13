//! 二维码识别前的灰度图预处理：尺寸归一化、反色（暗色模式白码黑底）与线性对比度拉伸。

use image::imageops::{resize, FilterType};
use image::GrayImage;

/// 超过此长边时按比例降采样，既提速也能平滑高噪点海报。
const MAX_LONG_EDGE: u32 = 1600;
/// 低于此短边时放大 2 倍，帮助解码极小截图中的二维码。
const MIN_SHORT_EDGE: u32 = 220;

/// 若图片过大或过小则返回缩放后的副本；尺寸适中时返回 `None` 避免多余拷贝。
pub(super) fn resize_for_detection(gray: &GrayImage) -> Option<GrayImage> {
    let (w, h) = gray.dimensions();
    if w == 0 || h == 0 {
        return None;
    }

    let long_edge = w.max(h);
    let short_edge = w.min(h);

    if long_edge > MAX_LONG_EDGE {
        let scale = f64::from(MAX_LONG_EDGE) / f64::from(long_edge);
        let new_w = ((f64::from(w) * scale).round() as u32).max(1);
        let new_h = ((f64::from(h) * scale).round() as u32).max(1);
        return Some(resize(gray, new_w, new_h, FilterType::Triangle));
    }

    if short_edge < MIN_SHORT_EDGE {
        let new_w = w.saturating_mul(2);
        let new_h = h.saturating_mul(2);
        return Some(resize(gray, new_w, new_h, FilterType::Triangle));
    }

    None
}

/// 灰度反色（255 - p），用于识别暗色主题下的白码黑底二维码。
pub(super) fn invert_luma(gray: &GrayImage) -> GrayImage {
    let (w, h) = gray.dimensions();
    let inverted: Vec<u8> = gray.as_raw().iter().map(|&p| 255 - p).collect();
    GrayImage::from_raw(w, h, inverted).expect("buffer length matches image dimensions")
}

/// 线性对比度拉伸；当动态范围本身已足够宽（>= 200）或纯色图时返回 `None`。
pub(super) fn stretch_contrast(gray: &GrayImage) -> Option<GrayImage> {
    let raw = gray.as_raw();
    if raw.is_empty() {
        return None;
    }

    let mut min_v = u8::MAX;
    let mut max_v = u8::MIN;
    for &p in raw {
        if p < min_v {
            min_v = p;
        }
        if p > max_v {
            max_v = p;
        }
    }

    let span = max_v.saturating_sub(min_v);
    if span == 0 || span >= 200 {
        return None;
    }

    let span_f = f32::from(span);
    let stretched: Vec<u8> = raw
        .iter()
        .map(|&p| ((f32::from(p - min_v) / span_f) * 255.0).round() as u8)
        .collect();
    let (w, h) = gray.dimensions();
    GrayImage::from_raw(w, h, stretched)
}
