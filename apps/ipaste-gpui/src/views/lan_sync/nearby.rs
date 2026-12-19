//! 同局域网附近设备列表（8s TTL 广播快照，需用户输入 6 位 PIN 才可发起配对）。

use gpui::{div, prelude::*, px, IntoElement};
use ipaste_sync::lan::discovery::NearbyPeerSnapshot;

use crate::theme::{ThemeTokens, CARD_RADIUS};

pub fn render_nearby_peers(peers: &[NearbyPeerSnapshot], theme: ThemeTokens) -> impl IntoElement {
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
                .child(format!("Nearby Devices ({})", peers.len())),
        );
    if peers.is_empty() {
        container = container.child(
            div()
                .text_size(px(12.))
                .text_color(theme.text_3)
                .child("No nearby peers broadcasting."),
        );
    } else {
        container = container.children(peers.iter().map(|peer| {
            div()
                .text_size(px(12.))
                .text_color(theme.text_1)
                .child(format!("{} (v{})", peer.device_name, peer.protocol_version))
        }));
    }
    container
}
