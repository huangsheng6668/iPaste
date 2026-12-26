//! 窄类型平台端口（无 GPUI 依赖、无通用 shell 执行/任意文件读取/无限制按键注入）。

use std::sync::Arc;

use ipaste_core::credentials::CredentialStore;
use ipaste_core::error::AppError;
use ipaste_core::model::{CapturedClipboardItem, PasteRequest, PasteResult};

use crate::capture::ScreenshotCapturePort;
use crate::instance::LegacyProcessProbe;
use crate::permissions::PermissionPort;

pub trait ClipboardPort: Send + Sync {
    fn read_current(&self) -> Result<Option<CapturedClipboardItem>, AppError>;
    fn write_text(&self, text: &str) -> Result<Option<u64>, AppError>;

    /// 返回当前平台剪贴板变更序号（Windows `GetClipboardSequenceNumber` / macOS `changeCount`），用于轮询快路径。
    fn current_change_id(&self) -> Option<u64> {
        None
    }

    /// 将本地图片文件写入系统剪贴板并返回写入后序号。
    fn write_image_file(&self, _path: &str) -> Result<Option<u64>, AppError> {
        Ok(None)
    }

    /// 检查给定 `(change_id, content_hash)` 是否属于本进程回写抑制窗口。
    fn is_self_write(&self, _change_id: Option<u64>, _content_hash: Option<&str>) -> bool {
        false
    }
}

pub trait PastePort: Send + Sync {
    /// 先写入剪贴板并记录抑制标记，再按目标窗口句柄恢复焦点并安全投递一次粘贴。
    fn apply_clip(&self, request: &PasteRequest) -> Result<PasteResult, AppError>;

    /// 在主面板弹出前捕获当前外部前台应用/窗口句柄，供后续粘贴恢复焦点。
    fn capture_frontmost_target(&self) {}
}

pub trait HotkeyPort: Send + Sync {
    fn update_main_shortcut(&self, shortcut: &str) -> Result<(), AppError>;
    fn update_ocr_shortcut(&self, shortcut: &str) -> Result<(), AppError>;
    fn set_enabled(&self, enabled: bool) -> Result<(), AppError>;
    fn unregister_all(&self);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayCaptureFrame {
    pub display_id: u32,
    pub width: u32,
    pub height: u32,
}

pub trait ScreenCapturePort: Send + Sync {
    fn capture_displays(&self) -> Result<Vec<DisplayCaptureFrame>, AppError>;
}

/// 平台能力聚合端口包：由宿主入口注入具体实现（测试与 Preview 注入安全隔离桩实现）。
pub struct PlatformPorts {
    pub credentials: Arc<dyn CredentialStore>,
    pub legacy_probe: Arc<dyn LegacyProcessProbe>,
    pub clipboard: Arc<dyn ClipboardPort>,
    pub paste: Arc<dyn PastePort>,
    pub hotkeys: Arc<dyn HotkeyPort>,
    /// 旧版窄抓屏端口：只上报显示器尺寸，不产生冻结帧。
    pub screen_capture: Arc<dyn ScreenCapturePort>,
    /// 截图 OCR 冻结帧端口：在遮罩窗口出现前冻结全部显示器像素。
    pub screenshot: Arc<dyn ScreenshotCapturePort>,
    pub permissions: Arc<dyn PermissionPort>,
}

/// Preview / 测试专用空操作安全端口：不触碰系统剪贴板、热键、屏幕或真实按键。
#[derive(Debug, Default)]
pub struct NoopClipboardPort;

impl ClipboardPort for NoopClipboardPort {
    fn read_current(&self) -> Result<Option<CapturedClipboardItem>, AppError> {
        Ok(None)
    }

    fn write_text(&self, _text: &str) -> Result<Option<u64>, AppError> {
        Ok(None)
    }
}

#[derive(Debug, Default)]
pub struct NoopPastePort;

impl PastePort for NoopPastePort {
    fn apply_clip(&self, _request: &PasteRequest) -> Result<PasteResult, AppError> {
        Ok(PasteResult {
            copied_to_clipboard: true,
            pasted_to_target: false,
            fallback_reason: Some("preview_noop_paste".to_string()),
        })
    }
}

#[derive(Debug, Default)]
pub struct NoopHotkeyPort;

impl HotkeyPort for NoopHotkeyPort {
    fn update_main_shortcut(&self, _shortcut: &str) -> Result<(), AppError> {
        Ok(())
    }

    fn update_ocr_shortcut(&self, _shortcut: &str) -> Result<(), AppError> {
        Ok(())
    }

    fn set_enabled(&self, _enabled: bool) -> Result<(), AppError> {
        Ok(())
    }

    fn unregister_all(&self) {}
}

#[derive(Debug, Default)]
pub struct NoopScreenCapturePort;

impl ScreenCapturePort for NoopScreenCapturePort {
    fn capture_displays(&self) -> Result<Vec<DisplayCaptureFrame>, AppError> {
        Ok(Vec::new())
    }
}
