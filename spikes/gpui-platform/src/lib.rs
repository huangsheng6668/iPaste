//! Task 0.3 GPUI spike：验证锁定版本的 GPUI 能在本机跑通「带文本输入的窗口」。
//!
//! 只保留冒烟测试需要的最小实现。真实窗口、托盘、热键、剪贴板、截图等平台能力
//! 不在本 spike 范围内。

mod text_input;

pub use text_input::TextInputWindow;

/// 用真实平台后端构造 GPUI 应用。冒烟测试走 `TestAppContext`（不弹真实窗口），
/// 不调用它；这个函数当前只是保留真实后端的构造入口，未被调用时其引用的 Windows
/// 平台后端代码不会被链接进测试二进制（实测测试 exe 不导入 user32/d3d11/dwrite）。
pub fn application() -> gpui::Application {
    gpui::Application::new()
}
