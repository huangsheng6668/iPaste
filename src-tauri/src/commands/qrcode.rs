// commands/qrcode.rs — 二维码识别 / 校验后安全打开链接

use tauri_plugin_opener::OpenerExt;

use crate::error::AppError;
use crate::models::ImageQrResult;

#[tauri::command]
pub(crate) async fn detect_image_qr_codes(
    app: tauri::AppHandle,
    image_path: String,
) -> Result<ImageQrResult, AppError> {
    super::ocr::ensure_recognizable_image_path(&app, &image_path)?;
    tauri::async_runtime::spawn_blocking(move || crate::qrcode::detect_image_qr_codes(&image_path))
        .await
        .map_err(|error| AppError::internal(error.to_string()))?
        .map_err(AppError::from)
}

#[tauri::command]
pub(crate) fn open_qr_url(app: tauri::AppHandle, url: String) -> Result<(), AppError> {
    let normalized = crate::qrcode::validate_open_url(&url).map_err(AppError::from)?;
    app.opener()
        .open_url(normalized, None::<&str>)
        .map_err(|error| AppError::internal(format!("打开链接失败：{error}")))
}
