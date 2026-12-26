//! 冻结帧截图端口的平台实现：Windows 经 xcap 逐屏抓取，未接线的平台显式返回不支持。
//!
//! 抓屏必须发生在任何遮罩窗口出现之前——一旦遮罩上屏，后续截到的就是遮罩像素而非桌面内容。
//! 错误信息只携带底层错误文本，绝不包含像素数据。

#[cfg(target_os = "windows")]
use std::sync::Arc;

use crate::capture::{CaptureError, DisplayFrame, ScreenshotCapturePort};

#[cfg(target_os = "windows")]
use xcap::Monitor;

/// 尚未接线真实抓屏的平台占位端口：显式返回不支持，绝不返回空帧伪装成功。
#[derive(Debug, Default)]
pub struct UnsupportedScreenshotPort;

impl ScreenshotCapturePort for UnsupportedScreenshotPort {
    fn freeze_displays(&self) -> Result<Vec<DisplayFrame>, CaptureError> {
        Err(CaptureError::UnsupportedPlatform)
    }
}

/// Windows 真实抓屏端口：逐个 xcap 监视器抓取整屏 RGBA 帧。
#[cfg(target_os = "windows")]
#[derive(Debug, Default)]
pub struct XcapScreenshotPort;

#[cfg(target_os = "windows")]
impl XcapScreenshotPort {
    /// 监视器名去掉路径分隔符作为 `display_id`；名称不可读或清理后为空时退化为 `"{x}x{y}"`。
    fn display_id(name: Option<&str>, origin: (i32, i32)) -> String {
        let cleaned: String = name
            .unwrap_or_default()
            .chars()
            .filter(|ch| *ch != '/' && *ch != '\\')
            .collect();
        if cleaned.is_empty() {
            format!("{}x{}", origin.0, origin.1)
        } else {
            cleaned
        }
    }
}

#[cfg(target_os = "windows")]
impl ScreenshotCapturePort for XcapScreenshotPort {
    fn freeze_displays(&self) -> Result<Vec<DisplayFrame>, CaptureError> {
        let monitors = Monitor::all()
            .map_err(|error| CaptureError::CaptureFailed(format!("枚举显示器失败：{error}")))?;
        if monitors.is_empty() {
            return Err(CaptureError::NoDisplays);
        }

        let mut frames = Vec::with_capacity(monitors.len());
        for monitor in &monitors {
            let x = monitor.x().map_err(|error| {
                CaptureError::CaptureFailed(format!("读取显示器横坐标失败：{error}"))
            })?;
            let y = monitor.y().map_err(|error| {
                CaptureError::CaptureFailed(format!("读取显示器纵坐标失败：{error}"))
            })?;
            let scale_factor = monitor.scale_factor().map_err(|error| {
                CaptureError::CaptureFailed(format!("读取显示器缩放比例失败：{error}"))
            })?;
            let image = monitor.capture_image().map_err(|error| {
                CaptureError::CaptureFailed(format!("截取显示器画面失败：{error}"))
            })?;

            // 物理尺寸以捕获图像的宽高为准：监视器上报的尺寸在缩放/旋转混合场景下不可靠。
            frames.push(DisplayFrame {
                display_id: Self::display_id(monitor.name().ok().as_deref(), (x, y)),
                physical_origin: (x, y),
                physical_size: (image.width(), image.height()),
                scale_factor: f64::from(scale_factor),
                immutable_pixels: Arc::new(image.into_raw()),
            });
        }
        Ok(frames)
    }
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::XcapScreenshotPort;

    #[test]
    fn display_id_strips_path_separators_and_falls_back_to_origin() {
        assert_eq!(
            XcapScreenshotPort::display_id(Some(r"\\.\DISPLAY1"), (0, 0)),
            ".DISPLAY1"
        );
        assert_eq!(
            XcapScreenshotPort::display_id(Some("a/b\\c"), (0, 0)),
            "abc"
        );
        assert_eq!(XcapScreenshotPort::display_id(Some(""), (0, 0)), "0x0");
        assert_eq!(
            XcapScreenshotPort::display_id(None, (-1920, 240)),
            "-1920x240"
        );
    }
}
