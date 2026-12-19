//! 已配对设备信任表视图（展示发送/接收三态模式与撤销状态，脱敏无密钥）。

use gpui::{div, prelude::*, px, IntoElement};
use ipaste_sync::lan::service::LanDeviceView;

use crate::theme::{ThemeTokens, CARD_RADIUS};

pub fn render_paired_devices(devices: &[LanDeviceView], theme: ThemeTokens) -> impl IntoElement {
    let mut container = div()
        .w_full()
        .p(px(10.))
        .rounded(px(CARD_RADIUS))
        .border_1()
        .border_color(theme.border_hairline)
        .bg(theme.surface)
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(12.))
                .text_color(theme.text_2)
                .child(format!("Paired Devices ({})", devices.len())),
        );
    if devices.is_empty() {
        container = container.child(
            div()
                .text_size(px(12.))
                .text_color(theme.text_3)
                .child("No paired devices yet."),
        );
    } else {
        container = container.children(devices.iter().map(|dev| {
            let status = if dev.revoked { "Revoked" } else { "Trusted" };
            div()
                .text_size(px(12.))
                .text_color(if dev.revoked {
                    theme.danger
                } else {
                    theme.text_1
                })
                .child(format!(
                    "{} [{status}] send={} recv={}",
                    dev.device_name,
                    dev.send_mode.as_db_str(),
                    dev.recv_mode.as_db_str()
                ))
        }));
    }
    container
}
