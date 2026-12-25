//! 原生 GPUI 更新弹窗视图（Hairline Ledger 令牌，含下载进度条、可交互检查/下载安装按钮与安全状态卡片）。

use gpui::{div, prelude::*, px, relative, App, FontWeight, IntoElement, MouseButton, Window};

use crate::assets::icon;
use crate::theme::{mono_font_family, ui_font_family, ThemeTokens, CARD_RADIUS, CONTROL_RADIUS};
use crate::updater::{UpdateDialogPhase, UpdateDialogState};
use crate::views::release_notes::{parse_release_notes, render_release_notes};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateDialogAction {
    CheckNow,
    DownloadAndInstall,
    CancelOrClose,
}

pub fn render_update_dialog(
    state: &UpdateDialogState,
    up_to_date_notice: bool,
    theme: ThemeTokens,
    on_action: impl Fn(UpdateDialogAction, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let (headline, detail, is_error, progress_pct, status_tag) = match &state.phase {
        UpdateDialogPhase::Idle => {
            if up_to_date_notice {
                (
                    format!("已是最新版本（v{}）", env!("CARGO_PKG_VERSION")),
                    "当前安装的 iPaste 已是最新签名版本，无需更新。".to_string(),
                    false,
                    None,
                    "UP TO DATE",
                )
            } else {
                (
                    "软件更新".to_string(),
                    "点击「检查更新」获取最新签名版本（支持 minisign 密码学验签与防降级校验）。"
                        .to_string(),
                    false,
                    None,
                    "IDLE",
                )
            }
        }
        UpdateDialogPhase::Checking => (
            "正在检查更新...".to_string(),
            "正在连接签名发布通道获取 latest.json 清单...".to_string(),
            false,
            None,
            "CHECKING",
        ),
        UpdateDialogPhase::Available { version, notes } => (
            format!("发现新版本 iPaste v{version}"),
            notes
                .clone()
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| "已验证的新版本就绪，点击「下载并安装」即可自动升级。".into()),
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
            "正在校验 SHA-256 摘要与 minisign 签名版本绑定...".to_string(),
            false,
            Some(100.0),
            "VERIFYING",
        ),
        UpdateDialogPhase::Installing { version } => (
            format!("正在安装 v{version}"),
            "正在释放旧实例锁并启动已验证的升级程序...".to_string(),
            false,
            Some(100.0),
            "INSTALLING",
        ),
        UpdateDialogPhase::RestartPending { version } => (
            format!("v{version} 已就绪"),
            "更新程序已启动，即将应用新版本并重新打开 iPaste。".to_string(),
            false,
            Some(100.0),
            "READY",
        ),
        UpdateDialogPhase::Failed { safe_code } => (
            "更新未完成".to_string(),
            format!("已安全保留当前版本未作改动（{safe_code}）"),
            true,
            None,
            "FAILED",
        ),
    };

    let can_check = matches!(
        state.phase,
        UpdateDialogPhase::Idle | UpdateDialogPhase::Failed { .. }
    );
    let can_install = matches!(state.phase, UpdateDialogPhase::Available { .. });
    let in_flight = state.install_in_flight || matches!(state.phase, UpdateDialogPhase::Checking);

    let on_check = on_action.clone();
    let on_install = on_action.clone();
    let on_close = on_action;

    // 只有「发现新版本」的 detail 是发布说明 Markdown；其余状态是普通提示文案
    let release_notes = match &state.phase {
        UpdateDialogPhase::Available { notes, .. } => notes
            .as_deref()
            .filter(|n| !n.trim().is_empty())
            .map(parse_release_notes),
        _ => None,
    };
    let notes_body = match release_notes {
        Some(blocks) => render_release_notes(&blocks, theme).into_any_element(),
        None => div()
            .text_size(px(12.5))
            .line_height(px(19.))
            .text_color(if is_error { theme.danger } else { theme.text_2 })
            .child(detail)
            .into_any_element(),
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
            // 占满操作栏之上的剩余高度；min_h_0 允许在日志很长时收缩，把溢出留给内部滚动区
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .gap(px(14.))
                .child(
                    div()
                        .flex_none()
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
                .child(
                    div()
                        .w_full()
                        .min_h_0()
                        .overflow_hidden()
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
                            // 日志唯一的高度不受限来源：放进可收缩的滚动区，操作栏永远留在窗口内
                            div()
                                .id("update-notes-scroll")
                                .w_full()
                                .min_h_0()
                                .overflow_y_scroll()
                                .debug_selector(|| "update-notes-scroll".into())
                                .child(notes_body),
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
        // 底部安全标识与操作按钮栏：不参与收缩，长日志只压缩上方的阅读区
        .child(
            div()
                .w_full()
                .flex_none()
                .pt(px(10.))
                .debug_selector(|| "update-actions".into())
                .border_t_1()
                .border_color(theme.border_hairline)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.))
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
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .h(px(30.))
                                .px(px(11.))
                                .rounded(px(CONTROL_RADIUS))
                                .cursor_pointer()
                                .border_1()
                                .border_color(theme.border_hairline)
                                .bg(theme.surface)
                                .hover(|s| s.bg(theme.surface_hover))
                                .flex()
                                .items_center()
                                .text_size(px(12.))
                                .text_color(theme.text_2)
                                .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
                                    cx.stop_propagation();
                                    on_close(UpdateDialogAction::CancelOrClose, window, cx);
                                })
                                .child(if in_flight { "取消" } else { "关闭" }),
                        )
                        .when(can_check, |row| {
                            row.child(
                                div()
                                    .h(px(30.))
                                    .px(px(12.))
                                    .rounded(px(CONTROL_RADIUS))
                                    .cursor_pointer()
                                    .bg(theme.accent_fill)
                                    .text_color(theme.on_accent_fill)
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
                                        cx.stop_propagation();
                                        on_check(UpdateDialogAction::CheckNow, window, cx);
                                    })
                                    .child(icon("refresh-cw", 12.5, theme.on_accent_fill))
                                    .child("检查更新"),
                            )
                        })
                        .when(can_install, |row| {
                            row.child(
                                div()
                                    .h(px(30.))
                                    .px(px(12.))
                                    .rounded(px(CONTROL_RADIUS))
                                    .cursor_pointer()
                                    .bg(theme.accent_fill)
                                    .text_color(theme.on_accent_fill)
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
                                        cx.stop_propagation();
                                        on_install(
                                            UpdateDialogAction::DownloadAndInstall,
                                            window,
                                            cx,
                                        );
                                    })
                                    .child(icon("download", 12.5, theme.on_accent_fill))
                                    .child("下载并安装"),
                            )
                        }),
                ),
        )
}
