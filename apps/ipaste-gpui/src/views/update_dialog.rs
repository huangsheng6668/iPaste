//! 原生 GPUI 更新弹窗视图（Hairline Ledger 令牌，含下载进度条与安全状态卡片，不渲染任何凭据）。

use gpui::{div, prelude::*, px, relative, FontWeight, IntoElement};

use crate::assets::icon;
use crate::theme::{mono_font_family, ui_font_family, ThemeTokens, CARD_RADIUS, CONTROL_RADIUS};
use crate::updater::{UpdateDialogPhase, UpdateDialogState};

pub fn render_update_dialog(state: &UpdateDialogState, theme: ThemeTokens) -> impl IntoElement {
    let (headline, detail, is_error, progress_pct, status_tag) = match &state.phase {
        UpdateDialogPhase::Idle => (
            "软件更新".to_string(),
            "点击检查更新以从签名发布通道获取最新版本（minisign 签名与版本防降级校验）。"
                .to_string(),
            false,
            None,
            "IDLE",
        ),
        UpdateDialogPhase::Checking => (
            "正在检查更新...".to_string(),
            "正在连接隔离原生更新通道获取签名清单...".to_string(),
            false,
            None,
            "CHECKING",
        ),
        UpdateDialogPhase::Available { version, notes } => (
            format!("发现新版本 iPaste v{version}"),
            notes
                .clone()
                .unwrap_or_else(|| "已验证的新版本就绪，可安全下载并替换当前二进制。".into()),
            false,
            None,
            "AVAILABLE",
        ),
        UpdateDialogPhase::Downloading {
            version,
            downloaded_bytes,
            total_bytes,
        } => {
            let (progress, pct) = match total_bytes {
                Some(total) if *total > 0 => {
                    let ratio =
                        ((*downloaded_bytes as f32 / *total as f32) * 100.0).clamp(0.0, 100.0);
                    (
                        format!("{downloaded_bytes} / {total} bytes ({ratio:.0}%)"),
                        Some(ratio),
                    )
                }
                _ => (format!("{downloaded_bytes} bytes"), None),
            };
            (
                format!("正在下载 v{version}"),
                progress,
                false,
                pct,
                "DOWNLOADING",
            )
        }
        UpdateDialogPhase::Verifying { version } => (
            format!("正在校验 v{version}"),
            "正在校验 SHA-256 摘要与 minisign 可信签名...".to_string(),
            false,
            Some(100.0),
            "VERIFYING",
        ),
        UpdateDialogPhase::Installing { version } => (
            format!("正在准备安装 v{version}"),
            "正在原子化暂存安装包并保留可回滚快照...".to_string(),
            false,
            Some(100.0),
            "STAGING",
        ),
        UpdateDialogPhase::RestartPending { version } => (
            format!("v{version} 已就绪"),
            "重启 iPaste 即可应用已验证的新版本。".to_string(),
            false,
            Some(100.0),
            "READY",
        ),
        UpdateDialogPhase::Failed { safe_code } => (
            "更新未完成".to_string(),
            format!("已安全保留原版本未作改动（错误码：{safe_code}）"),
            true,
            None,
            "FAILED",
        ),
    };

    div()
        .size_full()
        .font_family(ui_font_family())
        .bg(theme.bg_app)
        .p(px(18.))
        .flex()
        .flex_col()
        .justify_between()
        .gap(px(14.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(14.))
                // 头部品牌与状态徽标
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(
                                    div()
                                        .size(px(36.))
                                        .rounded(px(CARD_RADIUS))
                                        .bg(if is_error {
                                            theme.danger_bg
                                        } else {
                                            theme.accent_fill
                                        })
                                        .border_1()
                                        .border_color(if is_error {
                                            theme.danger_border
                                        } else {
                                            theme.accent_fill
                                        })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(icon(
                                            if is_error { "alert-circle" } else { "download" },
                                            18.0,
                                            if is_error {
                                                theme.danger
                                            } else {
                                                theme.on_accent_fill
                                            },
                                        )),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.))
                                        .child(
                                            div()
                                                .text_size(px(15.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(if is_error {
                                                    theme.danger
                                                } else {
                                                    theme.text_1
                                                })
                                                .child(headline),
                                        )
                                        .child(
                                            div()
                                                .font_family(mono_font_family())
                                                .text_size(px(11.))
                                                .text_color(theme.text_3)
                                                .child(format!(
                                                    "Current: v{}",
                                                    env!("CARGO_PKG_VERSION")
                                                )),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .px(px(8.))
                                .py(px(2.))
                                .rounded_full()
                                .border_1()
                                .border_color(if is_error {
                                    theme.danger_border
                                } else {
                                    theme.border_accent
                                })
                                .bg(if is_error {
                                    theme.danger_bg
                                } else {
                                    theme.accent_soft
                                })
                                .font_family(mono_font_family())
                                .text_size(px(10.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if is_error {
                                    theme.danger
                                } else {
                                    theme.accent_strong
                                })
                                .child(status_tag),
                        ),
                )
                // 详情与进度卡片
                .child(
                    div()
                        .w_full()
                        .p(px(14.))
                        .rounded(px(CARD_RADIUS))
                        .border_1()
                        .border_color(if is_error {
                            theme.danger_border
                        } else {
                            theme.border_hairline
                        })
                        .bg(if is_error {
                            theme.danger_bg
                        } else {
                            theme.surface
                        })
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .line_height(px(19.))
                                .text_color(if is_error { theme.danger } else { theme.text_2 })
                                .child(detail),
                        )
                        .when_some(progress_pct, |card, pct| {
                            card.child(
                                div()
                                    .w_full()
                                    .h(px(6.))
                                    .rounded_full()
                                    .bg(theme.surface_inset)
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .h_full()
                                            .w(relative(pct / 100.0))
                                            .rounded_full()
                                            .bg(theme.accent),
                                    ),
                            )
                        }),
                ),
        )
        // 底部校验说明栏
        .child(
            div()
                .w_full()
                .pt(px(10.))
                .border_t_1()
                .border_color(theme.border_hairline)
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .child(icon("shield", 12.5, theme.text_3))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme.text_3)
                                .child("minisign + requireSignedVersion"),
                        ),
                )
                .child(
                    div()
                        .px(px(10.))
                        .py(px(4.))
                        .rounded(px(CONTROL_RADIUS))
                        .border_1()
                        .border_color(theme.border_hairline)
                        .bg(theme.surface)
                        .font_family(mono_font_family())
                        .text_size(px(11.))
                        .text_color(theme.text_2)
                        .child("native-gpui"),
                ),
        )
}
