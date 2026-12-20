//! 设置窗口关于页签（版本、发布通道与原生 minisign 更新器全状态展示）。

use gpui::{div, prelude::*, px, IntoElement};
use ipaste_updater::service::UpdaterState;

use crate::i18n::PrimaryUiStrings;
use crate::theme::{ThemeTokens, CARD_RADIUS};

pub fn render_about_section(
    version: &str,
    channel: &str,
    updater_state: &UpdaterState,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
) -> impl IntoElement {
    let (status_text, is_error) = match updater_state {
        UpdaterState::Idle => ("Idle — Click Check for Updates".to_string(), false),
        UpdaterState::Checking => ("Checking for updates...".to_string(), false),
        UpdaterState::UpToDate { current_version } => {
            (format!("Up to date (v{current_version})"), false)
        }
        UpdaterState::Available { version, notes } => {
            let suffix = notes
                .as_deref()
                .map(|n| format!(" — {n}"))
                .unwrap_or_default();
            (format!("Update available: v{version}{suffix}"), false)
        }
        UpdaterState::Downloading {
            version,
            downloaded_bytes,
            total_bytes,
        } => match total_bytes {
            Some(total) if *total > 0 => (
                format!("Downloading v{version} ({downloaded_bytes}/{total} bytes)"),
                false,
            ),
            _ => (
                format!("Downloading v{version} ({downloaded_bytes} bytes)"),
                false,
            ),
        },
        UpdaterState::Verifying { version } => (
            format!("Verifying minisign signature for v{version}..."),
            false,
        ),
        UpdaterState::Installing { version } => {
            (format!("Staging verified update v{version}..."), false)
        }
        UpdaterState::ReadyToInstall { version } => {
            (format!("v{version} verified and ready to install"), false)
        }
        UpdaterState::RestartPending { version } => {
            (format!("v{version} installed — restart required"), false)
        }
        UpdaterState::Error { message } => (format!("Update error: {message}"), true),
    };

    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .text_size(px(15.))
                .text_color(theme.text_1)
                .child(strings.settings_about),
        )
        .child(
            div()
                .text_size(px(12.))
                .text_color(theme.text_2)
                .child(format!("iPaste v{version}")),
        )
        .child(
            div()
                .text_size(px(12.))
                .text_color(theme.text_3)
                .child(format!("Channel: {channel}")),
        )
        .child(
            div()
                .p(px(10.))
                .rounded(px(CARD_RADIUS))
                .border_1()
                .border_color(if is_error {
                    theme.danger
                } else {
                    theme.border_hairline
                })
                .bg(if is_error {
                    theme.danger_bg
                } else {
                    theme.surface_inset
                })
                .text_size(px(12.))
                .text_color(if is_error { theme.danger } else { theme.text_1 })
                .child(status_text),
        )
}
