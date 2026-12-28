//! iPaste 原生 GPUI 桌面入口（Foundation 引导层 + Primary UI 状态/视图/窗口）。

pub mod app;
pub mod assets;
pub mod bootstrap;
mod capture;
pub mod events;
pub mod format;
pub mod i18n;
pub mod image_util;
pub mod keyboard;
pub mod main_panel_state;
pub mod ocr_runtime;
pub mod ocr_state;
pub mod overlay_state;
pub mod screenshot_ocr;
pub mod search;
pub mod services;
pub mod sync;
pub mod text_input;
pub mod theme;
pub mod updater;
pub mod updater_runtime;
pub mod viewer_state;
pub mod views;
pub mod windows;

pub use bootstrap::AppBootstrap;
pub use events::EventBus;
pub use ocr_runtime::{OcrShared, ScreenshotBegin, ScreenshotCrop};
pub use screenshot_ocr::{
    start_screenshot_ocr, OcrResultOpener, ScreenshotFlow, ScreenshotFlowView,
};
pub use services::{AppCommands, AppContext, NativeAppConfig, UiTask};
pub use text_input::{bind_keys, utf16_offset_in_str, TextInputEvent, TextInputWindow};
