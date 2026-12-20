//! 设置窗口关于页签（品牌名片、版本号、发布通道与原生 minisign 更新器全状态展示）。

use gpui::{div, prelude::*, px, App, FontWeight, IntoElement, MouseButton, Window};
use ipaste_core::model::Language;
use ipaste_updater::service::UpdaterState;

use crate::assets::icon;
use crate::i18n::PrimaryUiStrings;
use crate::theme::{mono_font_family, ThemeTokens, CARD_RADIUS, CONTROL_RADIUS};
use crate::views::settings::general::{mono_pill, section_header};

pub fn render_about_section(
    version: &str,
    channel: &str,
    updater_state: &UpdaterState,
    language: Language,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
    on_open_updater: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let zh = matches!(language, Language::System | Language::ZhCn);
    let (status_text, is_error, progress_pct) = match updater_state {
        UpdaterState::Idle => (
            if zh {
                "就绪 — 点击检查更新获取最新版本".to_string()
            } else {
                "Idle — Click Check for Updates".to_string()
            },
            false,
            None,
        ),
        UpdaterState::Checking => (
            if zh {
                "正在检查更新...".to_string()
            } else {
                "Checking for updates...".to_string()
            },
            false,
            None,
        ),
        UpdaterState::UpToDate { current_version } => (
            if zh {
                format!("已是最新版本（v{current_version}）")
            } else {
                format!("Up to date (v{current_version})")
            },
            false,
            None,
        ),
        UpdaterState::Available { version, notes } => {
            let suffix = notes
                .as_deref()
                .map(|n| format!(" — {n}"))
                .unwrap_or_default();
            (
                if zh {
                    format!("发现新版本：v{version}{suffix}")
                } else {
                    format!("Update available: v{version}{suffix}")
                },
                false,
                None,
            )
        }
        UpdaterState::Downloading {
            version,
            downloaded_bytes,
            total_bytes,
        } => match total_bytes {
            Some(total) if *total > 0 => {
                let pct = ((*downloaded_bytes as f32 / *total as f32) * 100.0).clamp(0.0, 100.0);
                (
                    format!("Downloading v{version} ({downloaded_bytes}/{total} bytes)"),
                    false,
                    Some(pct),
                )
            }
            _ => (
                format!("Downloading v{version} ({downloaded_bytes} bytes)"),
                false,
                None,
            ),
        },
        UpdaterState::Verifying { version } => (
            format!("Verifying minisign signature for v{version}..."),
            false,
            Some(100.0),
        ),
        UpdaterState::Installing { version } => (
            format!("Staging verified update v{version}..."),
            false,
            Some(100.0),
        ),
        UpdaterState::ReadyToInstall { version } => (
            format!("v{version} verified and ready to install"),
            false,
            Some(100.0),
        ),
        UpdaterState::RestartPending { version } => (
            format!("v{version} installed — restart required"),
            false,
            Some(100.0),
        ),
        UpdaterState::Error { message } => (format!("Update error: {message}"), true, None),
    };

    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(section_header(
            strings.settings_about,
            if zh {
                "本地优先原生桌面剪贴板管理器（GPUI 原生架构）"
            } else {
                "Local-first native desktop clipboard manager powered by GPUI"
            },
            theme,
        ))
        // 品牌名片
        .child(
            div()
                .w_full()
                .p(px(14.))
                .rounded(px(CARD_RADIUS))
                .border_1()
                .border_color(theme.border_hairline)
                .bg(theme.surface)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(
                            div()
                                .size(px(40.))
                                .rounded(px(CARD_RADIUS))
                                .bg(theme.accent_fill)
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .child(icon("clipboard", 20.0, theme.on_accent_fill)),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(3.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .child(
                                            div()
                                                .text_size(px(15.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.text_1)
                                                .child("iPaste"),
                                        )
                                        .child(
                                            div()
                                                .px(px(6.))
                                                .py(px(1.))
                                                .rounded(px(4.))
                                                .bg(theme.accent_soft)
                                                .border_1()
                                                .border_color(theme.border_accent)
                                                .font_family(mono_font_family())
                                                .text_size(px(11.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.accent_strong)
                                                .child(format!("v{version}")),
                                        ),
                                )
                                .child(
                                    div()
                                        .font_family(mono_font_family())
                                        .text_size(px(11.))
                                        .text_color(theme.text_3)
                                        .child(format!("channel: {channel}")),
                                ),
                        ),
                )
                .child(
                    div()
                        .h(px(30.))
                        .px(px(12.))
                        .rounded(px(CONTROL_RADIUS))
                        .cursor_pointer()
                        .bg(theme.accent_fill)
                        .text_color(theme.on_accent_fill)
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
                            cx.stop_propagation();
                            on_open_updater(window, cx);
                        })
                        .child(icon("download", 13.0, theme.on_accent_fill))
                        .child(if zh { "检查更新" } else { "Check Updates" }),
                ),
        )
        // 更新状态卡
        .child(
            div()
                .w_full()
                .p(px(12.))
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
                    theme.surface_code
                })
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .child(icon(
                                    if is_error { "alert-circle" } else { "info" },
                                    14.0,
                                    if is_error {
                                        theme.danger
                                    } else {
                                        theme.accent_strong
                                    },
                                ))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(if is_error {
                                            theme.danger
                                        } else {
                                            theme.text_1
                                        })
                                        .child(status_text),
                                ),
                        )
                        .child(mono_pill("minisign", theme)),
                )
                .when_some(progress_pct, |card, pct| {
                    card.child(
                        div()
                            .w_full()
                            .h(px(5.))
                            .rounded_full()
                            .bg(theme.surface_inset)
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(pct / 100.0))
                                    .rounded_full()
                                    .bg(theme.accent),
                            ),
                    )
                }),
        )
}
