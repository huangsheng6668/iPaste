//! 局域网配对状态卡片：展示本机同步运行态、全局自动同步开关与当前 6 位 PIN（绝不显示私钥）。

use gpui::{div, prelude::*, px, FontWeight, IntoElement};

use crate::assets::icon;
use crate::theme::{mono_font_family, ThemeTokens, CARD_RADIUS, CONTROL_RADIUS};

pub fn render_pairing_card(
    running: bool,
    global_auto_sync: bool,
    active_pin: Option<&str>,
    theme: ThemeTokens,
) -> impl IntoElement {
    let status_text = if running { "运行中" } else { "已停止" };
    let auto_text = if global_auto_sync {
        "自动推送：开启"
    } else {
        "自动推送：暂停"
    };

    div()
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
                .py(px(10.))
                .border_b_1()
                .border_color(theme.border_hairline)
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(icon("wifi", 15.0, theme.accent_strong))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_1)
                                .child("本机同步节点（QUIC / iroh v5）"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .px(px(8.))
                                .py(px(2.))
                                .rounded_full()
                                .border_1()
                                .border_color(if running {
                                    theme.success_border
                                } else {
                                    theme.danger_border
                                })
                                .bg(if running {
                                    theme.success_soft
                                } else {
                                    theme.danger_bg
                                })
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .child(div().size(px(6.)).rounded_full().bg(if running {
                                    theme.success
                                } else {
                                    theme.danger
                                }))
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(if running {
                                            theme.success
                                        } else {
                                            theme.danger
                                        })
                                        .child(status_text),
                                ),
                        )
                        .child(
                            div()
                                .px(px(8.))
                                .py(px(2.))
                                .rounded_full()
                                .border_1()
                                .border_color(theme.border_hairline)
                                .bg(theme.surface_inset)
                                .text_size(px(11.))
                                .text_color(theme.text_2)
                                .child(auto_text),
                        ),
                ),
        )
        .child(
            div()
                .w_full()
                .px(px(14.))
                .py(px(12.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_1)
                                .child("同局域网 6 位短码配对"),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme.text_3)
                                .child("通过 UDP 42691 发现附近设备，传输层全程由 QUIC TLS 加密"),
                        ),
                )
                .child(match active_pin {
                    Some(pin) => div()
                        .px(px(12.))
                        .py(px(5.))
                        .rounded(px(CONTROL_RADIUS))
                        .border_1()
                        .border_color(theme.border_accent)
                        .bg(theme.accent_soft)
                        .font_family(mono_font_family())
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.accent_strong)
                        .child(pin.to_string()),
                    None => div()
                        .px(px(10.))
                        .py(px(4.))
                        .rounded(px(CONTROL_RADIUS))
                        .border_1()
                        .border_color(theme.border_hairline)
                        .bg(theme.surface_inset)
                        .font_family(mono_font_family())
                        .text_size(px(11.5))
                        .text_color(theme.text_3)
                        .child("未生成邀请码"),
                }),
        )
}
