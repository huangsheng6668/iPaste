//! 接收/发送路径的图片编解码（纯计算，不碰系统剪贴板）。
//!
//! 解码带尺寸与内存上限：对端是已配对设备，但仍不该让它用一个畸形图片头
//! 让本进程预分配超大位图。

use image::{ColorType, ImageEncoder};

use ipaste_core::model::CapturedClipboardItem;
use ipaste_core::util::{detect_clip_type, hash_bytes, hash_text, image_bytes_from_data_url};

use crate::lan::RgbaImage;

const MAX_DIMENSION: u32 = 32_768;
const MAX_ALLOC_BYTES: u64 = 256 * 1024 * 1024;
/// 解码后再转 RGBA 的上限。解码器的 `Limits` 管不到 `.to_rgba8()`：
/// 一张 256 MiB 的灰度图转成 RGBA 就是 1 GiB。
const MAX_RGBA_BYTES: u64 = 256 * 1024 * 1024;

fn decode_limits() -> image::Limits {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(MAX_ALLOC_BYTES);
    limits
}

fn rgba_over_budget(width: u32, height: u32) -> bool {
    u64::from(width) * u64::from(height) * 4 > MAX_RGBA_BYTES
}

/// 把 data URL 解码成 RGBA 位图。只接受 data URL：内容来自对端，
/// 不能被当成本机文件路径去读。
pub(crate) fn rgba_from_source(source: &str) -> Result<RgbaImage, String> {
    if !source.starts_with("data:image/") {
        return Err("不是图片 data URL".to_string());
    }
    let bytes = image_bytes_from_data_url(source)?;
    let make_reader = || {
        let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes.as_slice()))
            .with_guessed_format()
            .map_err(|error| error.to_string())?;
        reader.limits(decode_limits());
        Ok::<_, String>(reader)
    };
    // 先只读图片头里的尺寸，超限就不解码。
    let (width, height) = make_reader()?
        .into_dimensions()
        .map_err(|error| error.to_string())?;
    if rgba_over_budget(width, height) {
        return Err("图片过大，已拒收".to_string());
    }
    let decoded = make_reader()?
        .decode()
        .map_err(|error| error.to_string())?
        .to_rgba8();
    let (width, height) = (decoded.width() as usize, decoded.height() as usize);
    Ok(RgbaImage {
        width,
        height,
        bytes: decoded.into_raw(),
    })
}

pub(crate) fn rgba_to_png(image: &RgbaImage) -> Result<Vec<u8>, String> {
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(
            &image.bytes,
            image.width as u32,
            image.height as u32,
            ColorType::Rgba8.into(),
        )
        .map_err(|error| error.to_string())?;
    Ok(png)
}

/// 把对端发来的内容转成待入库的条目；空白文本返回 None。
pub(crate) fn captured_item_from_payload(
    clip_type: &str,
    text: &str,
) -> Result<Option<CapturedClipboardItem>, String> {
    if clip_type == "image" {
        let image = rgba_from_source(text)?;
        let png = rgba_to_png(&image)?;
        return Ok(Some(CapturedClipboardItem {
            clip_type: "image".to_string(),
            content_hash: hash_bytes(&png),
            preview_text: format!("{} x {}", image.width, image.height),
            text: String::new(),
            image_bytes: Some(png),
            display_name: None,
        }));
    }
    let normalized = text.trim();
    if normalized.is_empty() {
        return Ok(None);
    }
    let clip_type = match clip_type {
        "text" | "link" | "color" | "html" | "file" => clip_type.to_string(),
        _ => detect_clip_type(normalized),
    };
    Ok(Some(CapturedClipboardItem {
        clip_type,
        content_hash: hash_text(normalized),
        preview_text: ipaste_core::util::preview(normalized),
        text: normalized.to_string(),
        image_bytes: None,
        display_name: None,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;

    #[test]
    fn image_payload_becomes_a_png_backed_item() {
        let image = RgbaImage {
            width: 2,
            height: 1,
            bytes: vec![255, 0, 0, 255, 0, 255, 0, 255],
        };
        let png = rgba_to_png(&image).unwrap();
        let data_url = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&png)
        );
        let item = captured_item_from_payload("image", &data_url)
            .unwrap()
            .unwrap();
        assert_eq!(item.clip_type, "image");
        assert_eq!(item.content_hash, hash_bytes(&png));
        assert_eq!(item.preview_text, "2 x 1");
        assert_eq!(item.image_bytes.as_deref(), Some(png.as_slice()));
    }

    /// 对端发来的内容不能被当成本机文件路径去读，哪怕那个文件确实是一张图片。
    #[test]
    fn file_paths_from_the_peer_are_never_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret.png");
        let image = RgbaImage {
            width: 1,
            height: 1,
            bytes: vec![1, 2, 3, 255],
        };
        std::fs::write(&path, rgba_to_png(&image).unwrap()).unwrap();

        let err = captured_item_from_payload("image", path.to_str().unwrap()).unwrap_err();
        assert!(err.contains("data URL"), "实际错误：{err}");
        assert!(captured_item_from_payload("image", "/etc/hosts").is_err());
    }

    #[test]
    fn oversized_images_are_rejected_by_declared_dimensions() {
        // 8K 截图（3300 万像素）照常接收；灰度图膨胀成 1 GiB RGBA 的那档在解码前就拒收。
        assert!(!rgba_over_budget(7680, 4320));
        assert!(rgba_over_budget(16384, 16384));
        // 坏掉的 data URL 只报错，不 panic
        assert!(captured_item_from_payload("image", "data:image/png;base64,AAAA").is_err());
    }

    #[test]
    fn blank_text_is_rejected_and_declared_type_wins() {
        assert!(captured_item_from_payload("text", "   ").unwrap().is_none());
        // 类型以发送方声明为准；只有对端给了未知类型时才按内容推断。
        let item = captured_item_from_payload("text", "https://example.com")
            .unwrap()
            .unwrap();
        assert_eq!(item.clip_type, "text");
        let item = captured_item_from_payload("unknown", "https://example.com")
            .unwrap()
            .unwrap();
        assert_eq!(item.clip_type, "link");
    }
}
