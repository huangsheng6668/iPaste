//! iPaste 操作系统平台抽象与原生驱动层（路径、租约、单实例锁、凭据库、剪贴板、粘贴、全局热键与托盘）。

pub mod autostart;
pub mod capture;
pub mod credentials;
pub mod instance;
pub mod native_capture;
pub mod native_clipboard;
pub mod native_hotkey;
pub mod native_paste;
pub mod native_tray;
pub mod paths;
pub mod permissions;
pub mod ports;
