//! Task 0.3 GPUI spike 冒烟测试。
//!
//! 证明锁定版本的 GPUI 能在本机跑通「带文本输入的窗口」：键入的文本真的进入输入框，
//! 窗口随后干净关闭。输入只通过 GPUI 自己的测试支持（`TestAppContext::simulate_input`）
//! 注入，走的是 `Window::handle_input` 注册的输入处理器路径。这条路径只从
//! `PlatformInputHandler` 起与平台 IME 共用后续处理：`simulate_input` 固定以空 range
//! 调 `replace_text_in_range`，不经过平台 IME 消息，也不覆盖标记文本
//! （`replace_and_mark_text_in_range`），所以本测试不能当作 IME 已验证。
//! 测试不弹真实窗口、不注册热键、不碰系统剪贴板。

use gpui::{Entity, TestAppContext, VisualTestContext};
use gpui_platform_spike::TextInputWindow;

/// 键入内容覆盖字母、空格与数字，确认逐字符输入没有丢字。
const TYPED_TEXT: &str = "hello gpui 3";

#[gpui::test]
fn smoke_window_accepts_text_and_closes(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|window, cx| TextInputWindow::new(window, cx));
    assert_eq!(current_text(&view, cx), "", "输入框初始应为空");

    cx.simulate_input(TYPED_TEXT);

    assert_eq!(current_text(&view, cx), TYPED_TEXT, "键入的文本没有进入输入框");

    // 用户点关闭：先问 should-close 处理器，放行后平台才销毁窗口。
    // 测试里没有真实平台，销毁这一步用 remove_window 复现。
    assert!(cx.simulate_close(), "should-close 处理器拒绝了关闭请求");
    cx.update(|window, _cx| window.remove_window());
    cx.run_until_parked();
    assert!(
        cx.windows().is_empty(),
        "窗口关闭后仍留在应用的窗口列表里"
    );
}

fn current_text(view: &Entity<TextInputWindow>, cx: &mut VisualTestContext) -> String {
    cx.read(|app| view.read(app).text().to_owned())
}
