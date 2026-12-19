//! Task 0.3 / 0.4 GPUI spike：验证锁定版本 `gpui = "=0.2.2"` 的输入/IME/关闭契约、
//! 真实平台后端可执行文件构建，以及离线 minisign 更新包验签原型。

mod text_input;
pub mod updater;

pub use text_input::{bind_keys, utf16_offset_in_str, TextInputWindow};
