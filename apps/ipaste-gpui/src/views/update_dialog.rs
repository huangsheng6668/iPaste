//! 原生 GPUI 更新弹窗视图（Hairline Ledger 令牌，仅展示安全状态与进度，不渲染任何凭据）。

use gpui::{div, prelude::*, px, IntoElement};

use crate::theme::{ThemeTokens, CARD_RADIUS};
use crate::updater::{UpdateDialogPhase, UpdateDialogState};

pub fn render_update_dialog(state: &UpdateDialogState, theme: ThemeTokens) -> impl IntoElement {
    let (headline, detail, is_error) = match &state.phase {
        UpdateDialogPhase::Idle => (
            "Software Update".to_string(),
            "Ready to check.".to_string(),
            false,
        ),
        UpdateDialogPhase::Checking => (
            "Checking for Updates".to_string(),
            "Contacting isolated native update channel...".to_string(),
            false,
        ),
        UpdateDialogPhase::Available { version, notes } => (
            format!("iPaste v{version} Available"),
            notes
                .clone()
                .unwrap_or_else(|| "Verified native release ready to download.".into()),
            false,
        ),
        UpdateDialogPhase::Downloading {
            version,
            downloaded_bytes,
            total_bytes,
        } => {
            let progress = match total_bytes {
                Some(total) if *total > 0 => format!("{downloaded_bytes} / {total} bytes"),
                _ => format!("{downloaded_bytes} bytes"),
            };
            (format!("Downloading v{version}"), progress, false)
        }
        UpdateDialogPhase::Verifying { version } => (
            format!("Verifying v{version}"),
            "Checking SHA-256 digest and minisign signature...".to_string(),
            false,
        ),
        UpdateDialogPhase::Installing { version } => (
            format!("Installing v{version}"),
            "Staging atomically with rollback protection...".to_string(),
            false,
        ),
        UpdateDialogPhase::RestartPending { version } => (
            format!("v{version} Ready"),
            "Restart iPaste to finish applying the verified update.".to_string(),
            false,
        ),
        UpdateDialogPhase::Failed { safe_code } => (
            "Update Failed".to_string(),
            format!("Previous version preserved (code: {safe_code})"),
            true,
        ),
    };

    div()
        .size_full()
        .bg(theme.bg_app)
        .p(px(16.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .text_size(px(15.))
                .text_color(if is_error { theme.danger } else { theme.text_1 })
                .child(headline),
        )
        .child(
            div()
                .p(px(12.))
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
                    theme.surface
                })
                .text_size(px(12.))
                .text_color(if is_error { theme.danger } else { theme.text_2 })
                .child(detail),
        )
}
