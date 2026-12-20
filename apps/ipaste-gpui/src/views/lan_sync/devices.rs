//! 已配对设备信任表视图（展示发送/接收三态模式与撤销状态，脱敏无密钥）。

use gpui::{div, prelude::*, px, FontWeight, IntoElement};
use ipaste_sync::lan::service::LanDeviceView;

use crate::assets::icon;
use crate::theme::{mono_font_family, ThemeTokens, CARD_RADIUS};

pub fn render_paired_devices(devices: &[LanDeviceView], theme: ThemeTokens) -> impl IntoElement {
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
                        .child(icon("shield", 13.5, theme.accent_strong))
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_1)
                                .child("已配对信任设备"),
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
                        .child(devices.len().to_string()),
                ),
        );

    if devices.is_empty() {
        container = container.child(
            div()
                .px(px(14.))
                .py(px(14.))
                .text_size(px(12.))
                .text_color(theme.text_3)
                .child("尚未配对任何设备，可使用短码或跨网一次性邀请票据添加。"),
        );
    } else {
        container = container.children(devices.iter().enumerate().map(|(idx, dev)| {
            let status_label = if dev.revoked {
                "已撤销"
            } else {
                "已信任"
            };
            div()
                .w_full()
                .px(px(14.))
                .py(px(10.))
                .when(idx + 1 < devices.len(), |row| {
                    row.border_b_1().border_color(theme.border_hairline)
                })
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if dev.revoked {
                                    theme.text_3
                                } else {
                                    theme.text_1
                                })
                                .child(dev.device_name.clone()),
                        )
                        .child(
                            div()
                                .px(px(7.))
                                .py(px(1.))
                                .rounded_full()
                                .border_1()
                                .border_color(if dev.revoked {
                                    theme.danger_border
                                } else {
                                    theme.success_border
                                })
                                .bg(if dev.revoked {
                                    theme.danger_bg
                                } else {
                                    theme.success_soft
                                })
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if dev.revoked {
                                    theme.danger
                                } else {
                                    theme.success
                                })
                                .child(status_label),
                        ),
                )
                .child(
                    div()
                        .font_family(mono_font_family())
                        .text_size(px(11.))
                        .text_color(theme.text_3)
                        .child(format!(
                            "send:{} · recv:{}",
                            dev.send_mode.as_db_str(),
                            dev.recv_mode.as_db_str()
                        )),
                )
        }));
    }
    container
}
