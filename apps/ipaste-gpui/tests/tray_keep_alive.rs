//! 托盘常驻不变式：全部可见窗口关闭后，应用仍持有一个隐藏保活窗口。
//!
//! gpui 0.2.2 的 Windows 平台在窗口销毁时投递 `WM_GPUI_CLOSE_ONE_WINDOW`，被销毁的是
//! 最后一个窗口就 `PostQuitMessage(0)` 结束消息循环，托盘进程随之退出。无头测试观察不到
//! 真实 Win32 消息循环，这里验证的是该判定所依赖的不变式：平台窗口列表不会清空。

#![cfg(target_os = "windows")]

use gpui::{div, Context, IntoElement, Render, TestAppContext, Window};
use ipaste_gpui::windows::keep_alive::{
    ensure_tray_keep_alive_window, should_exit_without_tray, TrayKeepAliveWindow,
};

struct StubWindow;

impl Render for StubWindow {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn keep_alive_count(cx: &TestAppContext) -> usize {
    cx.windows()
        .iter()
        .filter(|handle| handle.downcast::<TrayKeepAliveWindow>().is_some())
        .count()
}

#[gpui::test]
fn keep_alive_window_survives_closing_every_other_window(cx: &mut TestAppContext) {
    cx.update(ensure_tray_keep_alive_window);
    assert_eq!(cx.windows().len(), 1, "保活窗口必须先于任何可见窗口就位");
    assert_eq!(keep_alive_count(cx), 1);

    let (_stub, scx) = cx.add_window_view(|_window, _cx| StubWindow);
    assert_eq!(scx.windows().len(), 2);

    // 与生产路径一致：热键 toggle、Esc、粘贴回填后都是 remove_window 销毁面板
    scx.update(|window, _cx| window.remove_window());
    scx.run_until_parked();

    assert_eq!(
        scx.windows().len(),
        1,
        "最后一个可见窗口关闭后保活窗口必须仍在，否则平台会结束消息循环"
    );
    assert_eq!(keep_alive_count(scx), 1);
}

#[gpui::test]
fn missing_tray_exits_only_after_last_visible_window_and_screenshot(cx: &mut TestAppContext) {
    assert!(cx.update(ensure_tray_keep_alive_window));
    let (_, panel) = cx.add_window_view(|_, _| StubWindow);
    assert!(!panel.read(|cx| should_exit_without_tray(cx, false)));
    panel.update(|window, _| window.remove_window());
    panel.run_until_parked();
    assert!(!cx.update(|cx| should_exit_without_tray(cx, true)));
    assert!(cx.update(|cx| should_exit_without_tray(cx, false)));
}

#[gpui::test]
fn keep_alive_window_is_created_only_once(cx: &mut TestAppContext) {
    cx.update(ensure_tray_keep_alive_window);
    cx.update(ensure_tray_keep_alive_window);
    assert_eq!(keep_alive_count(cx), 1, "重复调用不得堆积保活窗口");
}
