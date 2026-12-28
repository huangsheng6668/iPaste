//! 图片路径解析、安全有界解码、像素级旋转与舞台缩放计算（主线程零磁盘 I/O）。

use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::RenderImage;
use image::{Frame, ImageReader, Limits, RgbaImage};
use ipaste_platform::capture::DisplayFrame;
use smallvec::smallvec;

const IMAGE_MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
const IMAGE_MAX_DIMENSION: u32 = 32_768;
const IMAGE_MAX_ALLOC_BYTES: u64 = 256 * 1024 * 1024;

/// 解码后的 BGRA 像素直接交给 GPUI 持有，无需在查看器中再缓存一份原图。
#[derive(Debug, Clone)]
pub struct DecodedImage {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// 将存储中的图片路径字符串规范化为本地 `PathBuf`（供 `gpui::img(PathBuf)` 走 `Resource::Path`）。
pub fn resolve_image_file_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed
        .strip_prefix("file:///")
        .or_else(|| trimmed.strip_prefix("FILE:///"))
    {
        // Windows 盘符形式（file:///C:/foo.png）去掉前导斜杠，POSIX 保留根斜杠
        let bytes = rest.as_bytes();
        let path_str = if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            rest.to_string()
        } else {
            format!("/{rest}")
        };
        return Some(PathBuf::from(path_str));
    }
    Some(PathBuf::from(trimmed))
}

/// 在后台线程读取并安全解码本地图片为 BGRA 像素缓冲（受文件体积、尺寸与内存上限保护）。
pub fn load_image_bgra(path: &Path) -> Result<DecodedImage, String> {
    let meta = fs::metadata(path).map_err(|e| format!("无法访问图片文件：{e}"))?;
    if !meta.is_file() {
        return Err("图片路径不是有效文件".to_string());
    }
    if meta.len() > IMAGE_MAX_FILE_BYTES {
        return Err("图片文件超过 64MB 大小上限".to_string());
    }
    let bytes = fs::read(path).map_err(|e| format!("读取图片文件失败：{e}"))?;
    let mut reader = ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .map_err(|e| format!("识别图片格式失败：{e}"))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(IMAGE_MAX_DIMENSION);
    limits.max_image_height = Some(IMAGE_MAX_DIMENSION);
    limits.max_alloc = Some(IMAGE_MAX_ALLOC_BYTES);
    reader.limits(limits);
    let mut rgba = reader
        .decode()
        .map_err(|e| format!("解码图片失败：{e}"))?
        .into_rgba8();
    let (width, height) = rgba.dimensions();
    if width == 0 || height == 0 {
        return Err("图片尺寸无效".to_string());
    }
    // GPUI RenderImage 要求 BGRA 字节序
    for pixel in rgba.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    Ok(DecodedImage {
        width,
        height,
        bgra: rgba.into_raw(),
    })
}

/// 将冻结帧（RGBA8）转换为 GPUI 可直接绘制的 `RenderImage`（BGRA 字节序）。
pub fn frame_to_render_image(frame: &DisplayFrame) -> Arc<RenderImage> {
    let (w, h) = frame.physical_size;
    let mut bgra = frame.immutable_pixels.as_ref().clone();
    // GPUI RenderImage 要求 BGRA：逐像素交换 R(0) 与 B(2)
    for pixel in bgra.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    let buffer = RgbaImage::from_raw(w, h, bgra).expect("冻结帧像素长度与尺寸不符");
    Arc::new(RenderImage::new(smallvec![Frame::new(buffer)]))
}

/// 按顺时针 `0 / 90 / 180 / 270` 度旋转 BGRA 像素缓冲。
pub fn rotate_bgra(src: &DecodedImage, degrees: u16) -> (u32, u32, Vec<u8>) {
    rotate_pixels(src.width, src.height, &src.bgra, degrees)
}

fn rotate_pixels(width: u32, height: u32, bgra: &[u8], degrees: u16) -> (u32, u32, Vec<u8>) {
    let w = width as usize;
    let h = height as usize;
    let angle = degrees % 360;
    match angle {
        90 => {
            let mut out = vec![0u8; bgra.len()];
            for y in 0..h {
                for x in 0..w {
                    let src_idx = (y * w + x) * 4;
                    let dst_x = h - 1 - y;
                    let dst_y = x;
                    let dst_idx = (dst_y * h + dst_x) * 4;
                    out[dst_idx..dst_idx + 4].copy_from_slice(&bgra[src_idx..src_idx + 4]);
                }
            }
            (height, width, out)
        }
        180 => {
            let mut out = vec![0u8; bgra.len()];
            for y in 0..h {
                for x in 0..w {
                    let src_idx = (y * w + x) * 4;
                    let dst_x = w - 1 - x;
                    let dst_y = h - 1 - y;
                    let dst_idx = (dst_y * w + dst_x) * 4;
                    out[dst_idx..dst_idx + 4].copy_from_slice(&bgra[src_idx..src_idx + 4]);
                }
            }
            (width, height, out)
        }
        270 => {
            let mut out = vec![0u8; bgra.len()];
            for y in 0..h {
                for x in 0..w {
                    let src_idx = (y * w + x) * 4;
                    let dst_x = y;
                    let dst_y = w - 1 - x;
                    let dst_idx = (dst_y * h + dst_x) * 4;
                    out[dst_idx..dst_idx + 4].copy_from_slice(&bgra[src_idx..src_idx + 4]);
                }
            }
            (height, width, out)
        }
        _ => (width, height, bgra.to_vec()),
    }
}

fn viewer_pixels(image: &RenderImage) -> Result<(u32, u32, &[u8]), String> {
    let pixels = image
        .as_bytes(0)
        .ok_or_else(|| "图片没有可用的像素".to_string())?;
    let size = image.size(0);
    Ok((size.width.into(), size.height.into(), pixels))
}

/// Encode exactly the visible orientation, without decoding or rotating again.
/// The PNG encoder needs RGBA, so leave the displayed BGRA buffer untouched.
pub(crate) fn viewer_ocr_png(image: &RenderImage) -> Result<Vec<u8>, String> {
    use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
    let (width, height, pixels) = viewer_pixels(image)?;
    let mut rgba = pixels.to_vec();
    for pixel in rgba.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(&rgba, width, height, ExtendedColorType::Rgba8)
        .map_err(|err| err.to_string())?;
    if png.len() as u64 > IMAGE_MAX_FILE_BYTES {
        return Err("OCR 图片超过 64 MB".into());
    }
    Ok(png)
}

/// 生成供 GPUI 直接绘制的旋转后 `RenderImage`（含旋转后宽高）。
pub fn to_render_image(
    src: &DecodedImage,
    degrees: u16,
) -> Result<(u32, u32, Arc<RenderImage>), String> {
    let (w, h, bgra) = rotate_bgra(src, degrees);
    render_pixels(w, h, bgra)
}

impl DecodedImage {
    pub(crate) fn into_render_image(
        self,
        degrees: u16,
    ) -> Result<(u32, u32, Arc<RenderImage>), String> {
        if degrees.is_multiple_of(360) {
            render_pixels(self.width, self.height, self.bgra)
        } else {
            to_render_image(&self, degrees)
        }
    }
}

/// Rotate the current frame by a quarter turn. The operation just permutes
/// pixels, so four turns recover the original without a separate source copy.
pub(crate) fn rotate_viewer_image(
    image: &RenderImage,
) -> Result<(u32, u32, Arc<RenderImage>), String> {
    let (width, height, pixels) = viewer_pixels(image)?;
    let (w, h, rotated) = rotate_pixels(width, height, pixels, 90);
    render_pixels(w, h, rotated)
}

fn render_pixels(w: u32, h: u32, bgra: Vec<u8>) -> Result<(u32, u32, Arc<RenderImage>), String> {
    let buffer =
        RgbaImage::from_raw(w, h, bgra).ok_or_else(|| "构造渲染位图缓冲失败".to_string())?;
    Ok((
        w,
        h,
        Arc::new(RenderImage::new(smallvec![Frame::new(buffer)])),
    ))
}

/// 计算图片在给定舞台内的绘制尺寸：100% 为等比贴合舞台（Contain），其他百分比在此基础上缩放。
pub fn compute_stage_image_size(
    image_w: u32,
    image_h: u32,
    stage_w: f32,
    stage_h: f32,
    zoom_percent: u16,
) -> (f32, f32) {
    if image_w == 0 || image_h == 0 || stage_w <= 1.0 || stage_h <= 1.0 {
        return (0.0, 0.0);
    }
    let iw = image_w as f32;
    let ih = image_h as f32;
    let fit_scale = (stage_w / iw).min(stage_h / ih);
    let zoom = (zoom_percent.clamp(25, 400) as f32) / 100.0;
    let draw_w = (iw * fit_scale * zoom).max(1.0);
    let draw_h = (ih * fit_scale * zoom).max(1.0);
    (draw_w, draw_h)
}

/// 将平移偏移量钳制在溢出范围内，避免放大后拖离舞台出现大片空白。
pub fn clamp_pan_offset(
    pan_x: f32,
    pan_y: f32,
    draw_w: f32,
    draw_h: f32,
    stage_w: f32,
    stage_h: f32,
) -> (f32, f32) {
    let max_x = ((draw_w - stage_w) * 0.5).max(0.0);
    let max_y = ((draw_h - stage_h) * 0.5).max(0.0);
    (pan_x.clamp(-max_x, max_x), pan_y.clamp(-max_y, max_y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewer_moves_the_original_allocation_and_four_turns_restore_every_pixel() {
        let decoded = DecodedImage {
            width: 1024,
            height: 768,
            bgra: (0..1024 * 768 * 4).map(|i| (i % 251) as u8).collect(),
        };
        let allocation = decoded.bgra.as_ptr();
        let (_, _, mut current) = decoded.into_render_image(0).unwrap();
        assert_eq!(current.as_bytes(0).unwrap().as_ptr(), allocation);
        for (w, h) in [(768, 1024), (1024, 768), (768, 1024), (1024, 768)] {
            let previous = Arc::downgrade(&current);
            let (width, height, rotated) = rotate_viewer_image(&current).unwrap();
            assert_eq!((width, height), (w, h));
            current = rotated;
            assert!(previous.upgrade().is_none());
        }
        assert!(current
            .as_bytes(0)
            .unwrap()
            .iter()
            .enumerate()
            .all(|(i, b)| *b == (i % 251) as u8));
    }

    #[test]
    fn viewer_ocr_encodes_the_rotated_image_with_original_colors_and_alpha() {
        let decoded = DecodedImage {
            width: 2,
            height: 1,
            bgra: vec![10, 20, 30, 255, 40, 50, 60, 128],
        };
        let (_, _, source) = decoded.into_render_image(0).unwrap();
        let (_, _, rotated) = rotate_viewer_image(&source).unwrap();
        let png = viewer_ocr_png(&rotated).unwrap();
        assert_eq!(
            rotated.as_bytes(0).unwrap(),
            &[10, 20, 30, 255, 40, 50, 60, 128]
        );
        let image = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(image.dimensions(), (1, 2));
        assert_eq!(image.as_raw(), &[30, 20, 10, 255, 60, 50, 40, 128]);
    }

    #[test]
    fn frame_to_render_image_swaps_red_and_blue() {
        let frame = DisplayFrame {
            display_id: "display-a".into(),
            physical_origin: (0, 0),
            physical_size: (1, 1),
            scale_factor: 1.0,
            immutable_pixels: Arc::new(vec![1, 2, 3, 255]),
        };
        let render = frame_to_render_image(&frame);
        assert_eq!(render.as_bytes(0), Some([3, 2, 1, 255].as_slice()));
    }

    #[test]
    fn resolve_image_file_path_handles_plain_quoted_and_file_uri() {
        assert_eq!(resolve_image_file_path("   "), None);
        assert_eq!(
            resolve_image_file_path(r#" "C:\tmp\a.png" "#),
            Some(PathBuf::from(r"C:\tmp\a.png"))
        );
        assert_eq!(
            resolve_image_file_path("file:///C:/tmp/a.png"),
            Some(PathBuf::from("C:/tmp/a.png"))
        );
        assert_eq!(
            resolve_image_file_path("file:///tmp/a.png"),
            Some(PathBuf::from("/tmp/a.png"))
        );
    }

    #[test]
    fn rotate_bgra_swaps_dimensions_and_preserves_pixel_positions() {
        // 2x1 图：左像素=A(1,0,0,255)，右像素=B(2,0,0,255)
        let img = DecodedImage {
            width: 2,
            height: 1,
            bgra: vec![1, 0, 0, 255, 2, 0, 0, 255],
        };
        let (w90, h90, b90) = rotate_bgra(&img, 90);
        assert_eq!((w90, h90), (1, 2));
        assert_eq!(b90[0], 1);
        assert_eq!(b90[4], 2);

        let (w180, h180, b180) = rotate_bgra(&img, 180);
        assert_eq!((w180, h180), (2, 1));
        assert_eq!(b180[0], 2);
        assert_eq!(b180[4], 1);

        let (w270, h270, b270) = rotate_bgra(&img, 270);
        assert_eq!((w270, h270), (1, 2));
        assert_eq!(b270[0], 2);
        assert_eq!(b270[4], 1);
    }

    #[test]
    fn compute_stage_image_size_fits_at_100_and_scales_linearly() {
        let (w100, h100) = compute_stage_image_size(2000, 1000, 800.0, 600.0, 100);
        assert!((w100 - 800.0).abs() < 0.01);
        assert!((h100 - 400.0).abs() < 0.01);

        let (w200, h200) = compute_stage_image_size(2000, 1000, 800.0, 600.0, 200);
        assert!((w200 - 1600.0).abs() < 0.01);
        assert!((h200 - 800.0).abs() < 0.01);

        let (w50, h50) = compute_stage_image_size(2000, 1000, 800.0, 600.0, 50);
        assert!((w50 - 400.0).abs() < 0.01);
        assert!((h50 - 200.0).abs() < 0.01);

        let (px, py) = clamp_pan_offset(999.0, -999.0, w200, h200, 800.0, 600.0);
        assert!((px - 400.0).abs() < 0.01);
        assert!((py - (-100.0)).abs() < 0.01);
    }
}
