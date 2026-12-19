//! iPaste 原生 GPUI 桌面入口（Foundation 引导层 + 文本输入骨架）。

pub mod bootstrap;
pub mod events;
pub mod services;
mod text_input;

pub use bootstrap::AppBootstrap;
pub use events::EventBus;
pub use services::{AppCommands, AppContext, NativeAppConfig, UiTask};
pub use text_input::{bind_keys, utf16_offset_in_str, TextInputWindow};
