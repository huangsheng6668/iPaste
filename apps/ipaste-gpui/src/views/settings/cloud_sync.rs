//! 设置窗口自托管云同步页签（严格白名单说明 + 脱敏密钥状态，绝不渲染明文 API Key）。

use gpui::{div, prelude::*, px, IntoElement};
use ipaste_core::model::AppSettings;

use crate::i18n::PrimaryUiStrings;
use crate::theme::{ThemeTokens, CARD_RADIUS};

pub fn render_cloud_sync_section(
    settings: &AppSettings,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
) -> impl IntoElement {
    let endpoint = if settings.cloud.api_address.trim().is_empty() {
        "Not configured".to_string()
    } else {
        settings.cloud.api_address.clone()
    };
    let key_status = if settings.cloud.api_key.trim().is_empty() {
        "No API key saved"
    } else {
        "API key configured (masked)"
    };
    let enabled_label = if settings.cloud.enabled {
        "Enabled (saved text categories only)"
    } else {
        "Disabled"
    };

    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .text_size(px(15.))
                .text_color(theme.text_1)
                .child(strings.settings_cloud_sync),
        )
        .child(
            div()
                .p(px(10.))
                .rounded(px(CARD_RADIUS))
                .border_1()
                .border_color(theme.border_hairline)
                .bg(theme.surface_inset)
                .flex()
                .flex_col()
                .gap(px(6.))
                .text_size(px(12.))
                .text_color(theme.text_2)
                .child(format!("Status: {enabled_label}"))
                .child(format!("Endpoint: {endpoint}"))
                .child(format!("Credentials: {key_status}"))
                .child("Scope: Saved categories (text/link/color/html) & tombstones only; automatic history, images, and files are never uploaded."),
        )
}
