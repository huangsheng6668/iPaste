//! Task 0.3 GPUI spike：验证锁定版本的 GPUI 能在本机跑通「带文本输入的窗口」。
//!
//! 只保留冒烟测试需要的最小实现：一个文本输入视图。冒烟测试走 `TestAppContext`，
//! 不弹真实窗口；真实窗口、托盘、热键、剪贴板、截图等平台能力不在本 spike 范围内。

mod text_input;

pub use text_input::TextInputWindow;
