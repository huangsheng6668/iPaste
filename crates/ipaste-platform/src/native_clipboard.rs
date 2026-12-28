//! 真实跨平台系统剪贴板驱动（Windows / macOS，支持文本/链接/色值/位图/图片文件与回写去重抑制）。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use arboard::{Clipboard, Error as ClipboardError, ImageData};
use image::{ImageEncoder, Limits};
use ipaste_core::error::AppError;
use ipaste_core::model::{CapturedClipboardItem, PasteRequest};
use ipaste_core::util::{detect_clip_type, hash_bytes, hash_text, preview};

use crate::ports::{ClipboardPort, PasteWrite};

const IMAGE_FILE_EXTENSIONS: [&str; 6] = ["png", "jpg", "jpeg", "webp", "gif", "ico"];
const IMAGE_MAX_DIMENSION: u32 = 32_768;
const IMAGE_MAX_ALLOC_BYTES: u64 = 256 * 1024 * 1024;
const IMAGE_MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Default)]
struct WriteMarker {
    change_id: Option<u64>,
    content_hash: Option<String>,
}

/// 真实操作系统剪贴板实现（内部持有回写抑制标记，防止粘贴/写回后触发自捕获循环）。
#[derive(Debug, Default)]
pub struct NativeClipboardPort {
    last_write: Mutex<WriteMarker>,
}

impl NativeClipboardPort {
    pub fn new() -> Self {
        Self::default()
    }

    fn write_payload(
        &self,
        text: &str,
        image: bool,
        ready: &dyn Fn() -> bool,
    ) -> Result<PasteWrite, AppError> {
        let (hash, pixels) = if image {
            let bytes = read_bounded_image_bytes(Path::new(text))?;
            let rgba = decode_bounded_rgba(&bytes)?;
            let (width, height) = rgba.dimensions();
            (
                hash_bytes(&bytes),
                Some(ImageData {
                    width: width as usize,
                    height: height as usize,
                    bytes: std::borrow::Cow::Owned(rgba.into_raw()),
                }),
            )
        } else {
            (hash_text(text.trim()), None)
        };

        // Image decoding can outlive the panel or a newer external copy.
        // Keep the final check next to the write, inside the marker lock.
        self.write_marked(hash, ready, || {
            let mut clipboard = Clipboard::new()
                .map_err(|e| AppError::internal(format!("无法访问系统剪贴板：{e}")))?;
            if let Some(image) = pixels {
                clipboard
                    .set_image(image)
                    .map_err(|e| AppError::internal(format!("写入剪贴板图片失败：{e}")))?;
            } else {
                clipboard
                    .set_text(text)
                    .map_err(|e| AppError::internal(format!("写入系统剪贴板失败：{e}")))?;
            }
            Ok(platform_clipboard_change_id())
        })
    }

    fn copy(&self, text: &str, image: bool) -> Result<Option<u64>, AppError> {
        match self.write_payload(text, image, &|| true)? {
            PasteWrite::Written(id) => Ok(id),
            PasteWrite::Cancelled => unreachable!("unconditional copy"),
        }
    }

    // A poll observing a new revision must not see the marker for the previous one.
    fn write_marked(
        &self,
        content_hash: String,
        ready: &dyn Fn() -> bool,
        write: impl FnOnce() -> Result<Option<u64>, AppError>,
    ) -> Result<PasteWrite, AppError> {
        let mut marker = self.last_write.lock().unwrap_or_else(|e| e.into_inner());
        if !ready() {
            return Ok(PasteWrite::Cancelled);
        }
        let change_id = write()?;
        *marker = WriteMarker {
            change_id,
            content_hash: Some(content_hash),
        };
        Ok(PasteWrite::Written(change_id))
    }
}

/// 采样当前平台剪贴板序号（无副作用、极低开销，适合后台轮询快路径）。
#[cfg(target_os = "windows")]
pub fn platform_clipboard_change_id() -> Option<u64> {
    use windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber;
    let value = unsafe { GetClipboardSequenceNumber() };
    (value != 0).then_some(value as u64)
}

#[cfg(target_os = "macos")]
pub fn platform_clipboard_change_id() -> Option<u64> {
    use objc2_app_kit::NSPasteboard;
    let value = NSPasteboard::generalPasteboard().changeCount();
    (value >= 0).then_some(value as u64)
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
pub fn platform_clipboard_change_id() -> Option<u64> {
    None
}

#[test]
fn copying_same_text_again_is_a_new_change() {
    let port = NativeClipboardPort::new();
    port.write_marked("x".into(), &|| true, || Ok(Some(10)))
        .unwrap();
    assert!(port
        .write_marked("y".into(), &|| true, || Err(AppError::ClipboardBusy))
        .is_err());
    assert!(port.is_self_write(Some(10), None));
    assert!(port.is_self_write(None, Some("x")));
    assert!(!port.is_self_write(Some(11), Some("x")));
}

#[test]
fn cancelled_image_paste_preserves_the_previous_write_marker() {
    let port = NativeClipboardPort::new();
    port.write_marked("old".into(), &|| true, || Ok(Some(8)))
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fixture.png");
    image::RgbaImage::new(8, 8).save(&path).unwrap();
    let request = PasteRequest {
        history_id: "fixture".into(),
        clip_type: "image".into(),
        text: path.to_string_lossy().into_owned(),
    };
    let cancelled = port.write_for_paste(&request, &|| false).unwrap();
    assert!(matches!(cancelled, PasteWrite::Cancelled));
    assert!(port.is_self_write(Some(8), None));
    assert!(port.is_self_write(None, Some("old")));
}

impl ClipboardPort for NativeClipboardPort {
    fn current_change_id(&self) -> Option<u64> {
        platform_clipboard_change_id()
    }

    fn is_self_write(&self, change_id: Option<u64>, content_hash: Option<&str>) -> bool {
        let guard = self.last_write.lock().unwrap_or_else(|e| e.into_inner());
        if let (Some(cur), Some(marked)) = (change_id, guard.change_id) {
            return cur == marked;
        }
        if let (Some(cur_h), Some(marked_h)) = (content_hash, guard.content_hash.as_deref()) {
            if cur_h == marked_h {
                return true;
            }
        }
        false
    }

    fn read_current(&self) -> Result<Option<CapturedClipboardItem>, AppError> {
        let mut clipboard = Clipboard::new().map_err(|e| match e {
            ClipboardError::ClipboardOccupied => AppError::ClipboardBusy,
            _ => AppError::internal(format!("无法访问系统剪贴板：{e}")),
        })?;

        #[cfg(target_os = "macos")]
        if let Some(item) = read_image_file_list(&mut clipboard)? {
            return Ok(Some(item));
        }

        match clipboard.get_image() {
            Ok(img) => return captured_item_from_image(&img).map(Some),
            Err(err) if format_not_available(&err) => {}
            Err(ClipboardError::ClipboardOccupied) => return Err(AppError::ClipboardBusy),
            Err(err) => {
                return Err(AppError::internal(format!("读取剪贴板图片失败：{err}")));
            }
        }

        #[cfg(not(target_os = "macos"))]
        if let Some(item) = read_image_file_list(&mut clipboard)? {
            return Ok(Some(item));
        }

        match clipboard.get_text() {
            Ok(text) => {
                let normalized = text.trim();
                if normalized.is_empty() {
                    return Ok(None);
                }
                Ok(Some(CapturedClipboardItem {
                    clip_type: detect_clip_type(normalized),
                    content_hash: hash_text(normalized),
                    preview_text: preview(normalized),
                    text: normalized.to_string(),
                    image_bytes: None,
                    display_name: None,
                }))
            }
            Err(err) if format_not_available(&err) => Ok(None),
            Err(ClipboardError::ClipboardOccupied) => Err(AppError::ClipboardBusy),
            Err(err) => Err(AppError::internal(format!("读取剪贴板文本失败：{err}"))),
        }
    }

    fn write_text(&self, text: &str) -> Result<Option<u64>, AppError> {
        self.copy(text, false)
    }

    fn write_image_file(&self, path: &str) -> Result<Option<u64>, AppError> {
        self.copy(path, true)
    }

    fn write_for_paste(
        &self,
        request: &PasteRequest,
        ready: &dyn Fn() -> bool,
    ) -> Result<PasteWrite, AppError> {
        self.write_payload(&request.text, request.clip_type == "image", ready)
    }
}

fn format_not_available(error: &ClipboardError) -> bool {
    matches!(
        error,
        ClipboardError::ContentNotAvailable | ClipboardError::ConversionFailure
    )
}

fn read_image_file_list(
    clipboard: &mut Clipboard,
) -> Result<Option<CapturedClipboardItem>, AppError> {
    match clipboard.get().file_list() {
        Ok(paths) => captured_item_from_file_list(&paths),
        Err(err) if format_not_available(&err) => Ok(None),
        Err(ClipboardError::ClipboardOccupied) => Err(AppError::ClipboardBusy),
        Err(err) => Err(AppError::internal(format!("读取剪贴板文件列表失败：{err}"))),
    }
}

fn captured_item_from_file_list(
    paths: &[PathBuf],
) -> Result<Option<CapturedClipboardItem>, AppError> {
    let [path] = paths else {
        return Ok(None);
    };
    let is_img = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|ext| IMAGE_FILE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
        .unwrap_or(false);
    if !is_img || !path.is_file() {
        return Ok(None);
    }
    let raw = read_bounded_image_bytes(path)?;
    let rgba = decode_bounded_rgba(&raw)?;
    let (w, h) = rgba.dimensions();
    let png = encode_png(w, h, rgba.as_raw())?;
    let hash = hash_bytes(&png);
    Ok(Some(CapturedClipboardItem {
        clip_type: "image".to_string(),
        content_hash: hash,
        preview_text: format!("{w} x {h}"),
        text: String::new(),
        image_bytes: Some(png),
        display_name: None,
    }))
}

fn captured_item_from_image(image: &ImageData<'_>) -> Result<CapturedClipboardItem, AppError> {
    let width = u32::try_from(image.width).map_err(|_| AppError::internal("剪贴板图片尺寸非法"))?;
    let height =
        u32::try_from(image.height).map_err(|_| AppError::internal("剪贴板图片尺寸非法"))?;
    if width == 0 || height == 0 || width > IMAGE_MAX_DIMENSION || height > IMAGE_MAX_DIMENSION {
        return Err(AppError::internal("剪贴板图片尺寸超出允许上限"));
    }
    let png = encode_png(width, height, &image.bytes)?;
    let hash = hash_bytes(&png);
    Ok(CapturedClipboardItem {
        clip_type: "image".to_string(),
        content_hash: hash,
        preview_text: format!("{width} x {height}"),
        text: String::new(),
        image_bytes: Some(png),
        display_name: None,
    })
}

fn read_bounded_image_bytes(path: &Path) -> Result<Vec<u8>, AppError> {
    let meta = fs::metadata(path)
        .map_err(|e| AppError::internal(format!("无法读取图片文件元信息：{e}")))?;
    if meta.len() > IMAGE_MAX_FILE_BYTES {
        return Err(AppError::internal("图片文件超过 64MB 大小上限"));
    }
    fs::read(path).map_err(|e| AppError::internal(format!("读取图片文件失败：{e}")))
}

fn decode_bounded_rgba(bytes: &[u8]) -> Result<image::RgbaImage, AppError> {
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| AppError::internal(format!("识别图片格式失败：{e}")))?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(IMAGE_MAX_DIMENSION);
    limits.max_image_height = Some(IMAGE_MAX_DIMENSION);
    limits.max_alloc = Some(IMAGE_MAX_ALLOC_BYTES);
    reader.limits(limits);
    let dyn_img = reader
        .decode()
        .map_err(|e| AppError::internal(format!("解码图片失败：{e}")))?;
    Ok(dyn_img.to_rgba8())
}

fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, AppError> {
    let mut out = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut out);
    encoder
        .write_image(rgba, width, height, image::ExtendedColorType::Rgba8)
        .map_err(|e| AppError::internal(format!("编码 PNG 失败：{e}")))?;
    Ok(out)
}
