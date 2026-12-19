//! 局域网配对状态卡片：展示本机同步运行态、全局自动同步开关与当前 6 位 PIN（绝不显示私钥）。

use gpui::{div, prelude::*, px, IntoElement};

use crate::theme::{ThemeTokens, CARD_RADIUS};

pub fn render_pairing_card(
    running: bool,
    global_auto_sync: bool,
    active_pin: Option<&str>,
    theme: ThemeTokens,
) -> impl IntoElement {
    let status = if running { "Running" } else { "Stopped" };
    let auto_sync = if global_auto_sync {
        "Enabled"
    } else {
        "Paused"
    };
    let pin_label = match active_pin {
        Some(pin) => format!("Active PIN: {pin}"),
        None => "No active PIN / ticket".to_string(),
    };
    div()
        .w_full()
        .p(px(10.))
        .rounded(px(CARD_RADIUS))
        .border_1()
        .border_color(theme.border_hairline)
        .bg(theme.surface)
        .flex()
        .flex_col()
        .gap(px(4.))
        .text_size(px(12.))
        .text_color(theme.text_1)
        .child(format!("LAN Sync: {status} | Auto-Sync: {auto_sync}"))
        .child(div().text_color(theme.text_2).child(pin_label))
}
