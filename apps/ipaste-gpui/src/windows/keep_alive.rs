//! 托盘常驻保活窗口。
//!
//! gpui 0.2.2 的 Windows 平台在窗口销毁时投递 `WM_GPUI_CLOSE_ONE_WINDOW`；被销毁的是
//! 最后一个窗口（平台窗口列表清空）就 `PostQuitMessage(0)` 结束消息循环，整个进程随之
//! 退出。托盘应用在主面板、设置等可见窗口全部关闭后仍须驻留，所以生产模式启动时先建立
//! 一个永不显示的保活窗口，保证平台窗口列表不会清空。显式退出（托盘菜单「退出」、更新器
//! 安装前关闭）走 `App::quit`，不经过这条路径，不受影响。
//!
//! macOS 的 AppKit 在最后一个窗口关闭后默认保持应用运行，无需（也不创建）保活窗口。

#[cfg(not(target_os = "windows"))]
use gpui::App;
#[cfg(target_os = "windows")]
use gpui::{div, App, AppContext, Context, IntoElement, Render, Window, WindowKind, WindowOptions};

/// 保活窗口的空根视图：只用于持有窗口，不渲染任何内容。
#[cfg(target_os = "windows")]
pub struct TrayKeepAliveWindow;

#[cfg(target_os = "windows")]
impl Render for TrayKeepAliveWindow {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// 确保托盘保活窗口存在（幂等）。
#[cfg(target_os = "windows")]
pub fn ensure_tray_keep_alive_window(cx: &mut App) -> bool {
    let exists = cx
        .windows()
        .iter()
        .any(|handle| handle.downcast::<TrayKeepAliveWindow>().is_some());
    if exists {
        return true;
    }

    let options = WindowOptions {
        // PopUp 在 Windows 上带 WS_EX_TOOLWINDOW：即使被意外显示也不会进入任务栏或 Alt+Tab
        kind: WindowKind::PopUp,
        show: false,
        focus: false,
        ..Default::default()
    };
    // 创建失败时窗口行为退回修复前（关闭最后一个窗口即退出），不阻断启动
    cx.open_window(options, |_, cx| cx.new(|_| TrayKeepAliveWindow))
        .is_ok()
}

/// macOS 的 AppKit 在最后一个窗口关闭后默认保持应用运行，无需保活窗口。
#[cfg(not(target_os = "windows"))]
pub fn ensure_tray_keep_alive_window(_cx: &mut App) -> bool {
    true
}

/// If tray initialization fails, act like a normal desktop app. Closing the
/// panel while capturing a screenshot is a temporary transition, not a quit.
pub fn should_exit_without_tray(cx: &App, taking_screenshot: bool) -> bool {
    if taking_screenshot {
        return false;
    }
    #[cfg(target_os = "windows")]
    {
        cx.windows()
            .iter()
            .all(|h| h.downcast::<TrayKeepAliveWindow>().is_some())
    }
    #[cfg(not(target_os = "windows"))]
    cx.windows().is_empty()
}
