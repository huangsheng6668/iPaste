//! 同局域网附近设备列表（8s TTL 广播快照，需用户输入 6 位 PIN 才可发起配对）。

use gpui::{div, prelude::*, px, FontWeight, IntoElement};
use ipaste_sync::lan::discovery::NearbyPeerSnapshot;

use crate::assets::icon;
use crate::theme::{mono_font_family, ThemeTokens, CARD_RADIUS};

pub fn render_nearby_peers(peers: &[NearbyPeerSnapshot], theme: ThemeTokens) -> impl IntoElement {
    let mut container = div()
        .w_full()
        .rounded(px(CARD_RADIUS))
        .border_1()
        .border_color(theme.border_hairline)
        .bg(theme.surface)
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(
            div()
                .w_full()
                .px(px(14.))
                .py(px(9.))
                .border_b_1()
                .border_color(theme.border_hairline)
                .bg(theme.surface_code)
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(icon("monitor", 13.5, theme.text_2))
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_1)
                                .child("附近设备"),
                        ),
                )
                .child(
                    div()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded_full()
                        .bg(theme.surface_inset)
                        .font_family(mono_font_family())
                        .text_size(px(10.5))
                        .text_color(theme.text_2)
                        .child(peers.len().to_string()),
                ),
        );

    if peers.is_empty() {
        container = container.child(
            div()
                .px(px(14.))
                .py(px(14.))
                .text_size(px(12.))
                .text_color(theme.text_3)
                .child("当前局域网内暂未发现正在广播配对的设备。"),
        );
    } else {
        container = container.children(peers.iter().enumerate().map(|(idx, peer)| {
            div()
                .w_full()
                .px(px(14.))
                .py(px(9.))
                .when(idx + 1 < peers.len(), |row| {
                    row.border_b_1().border_color(theme.border_hairline)
                })
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_1)
                        .child(peer.device_name.clone()),
                )
                .child(
                    div()
                        .px(px(7.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .bg(theme.surface_inset)
                        .font_family(mono_font_family())
                        .text_size(px(10.5))
                        .text_color(theme.text_2)
                        .child(format!("v{}", peer.protocol_version)),
                )
        }));
    }
    container
}
