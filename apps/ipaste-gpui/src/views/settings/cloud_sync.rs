//! 设置窗口自托管云同步页签（严格白名单说明 + 脱敏密钥状态，绝不渲染明文 API Key）。

use gpui::{div, prelude::*, px, IntoElement};
use ipaste_core::model::{AppSettings, Language};

use crate::assets::icon;
use crate::i18n::PrimaryUiStrings;
use crate::theme::{ThemeTokens, CONTROL_RADIUS};
use crate::views::settings::general::{
    mono_pill, section_header, setting_row, settings_card, status_pill,
};

pub fn render_cloud_sync_section(
    settings: &AppSettings,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
) -> impl IntoElement {
    let zh = matches!(settings.language, Language::System | Language::ZhCn);
    let endpoint = if settings.cloud.api_address.trim().is_empty() {
        if zh {
            "未设置".to_string()
        } else {
            "Not configured".to_string()
        }
    } else {
        settings.cloud.api_address.clone()
    };
    let has_key = !settings.cloud.api_key.trim().is_empty();
    let key_status = if has_key {
        if zh {
            "已配置（脱敏）"
        } else {
            "Saved (masked)"
        }
    } else if zh {
        "未保存密钥"
    } else {
        "No API key"
    };

    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(section_header(
            strings.settings_cloud_sync,
            if zh {
                "连接自托管同步 API，仅同步分类与保存的文本类快照"
            } else {
                "Self-hosted sync API for saved text categories only"
            },
            theme,
        ))
        .child(
            settings_card(theme)
                .child(setting_row(
                    if zh { "同步状态" } else { "Sync Status" },
                    if zh {
                        "启用后按需与自托管服务端双向同步分类快照"
                    } else {
                        "Bi-directional sync for saved category snapshots"
                    },
                    status_pill(
                        if settings.cloud.enabled {
                            if zh { "已启用" } else { "Enabled" }
                        } else if zh {
                            "未启用"
                        } else {
                            "Disabled"
                        },
                        settings.cloud.enabled,
                        theme,
                    ),
                    true,
                    theme,
                ))
                .child(setting_row(
                    if zh { "服务端地址" } else { "API Endpoint" },
                    if zh { "自托管云同步接口基础地址" } else { "Base URL of your sync server" },
                    mono_pill(&endpoint, theme),
                    true,
                    theme,
                ))
                .child(setting_row(
                    if zh { "认证凭据" } else { "API Credentials" },
                    if zh {
                        "API Key 仅托管于系统凭据库，界面永不回显明文"
                    } else {
                        "Stored securely in OS keyring; never rendered in plaintext"
                    },
                    mono_pill(key_status, theme),
                    false,
                    theme,
                )),
        )
        .child(
            div()
                .w_full()
                .px(px(12.))
                .py(px(10.))
                .rounded(px(CONTROL_RADIUS))
                .border_1()
                .border_color(theme.border_hairline)
                .bg(theme.surface_code)
                .flex()
                .items_center()
                .gap(px(8.))
                .child(icon("shield", 14.0, theme.accent_strong))
                .child(
                    div()
                        .flex_1()
                        .text_size(px(11.5))
                        .line_height(px(17.))
                        .text_color(theme.text_2)
                        .child(if zh {
                            "同步白名单：仅包含用户主动保存的文本/链接/色值/HTML 分类快照与删除墓碑；自动剪贴板历史、图片与文件永不上传。"
                        } else {
                            "Strict whitelist: only saved text/link/color/HTML category snapshots & tombstones sync; automatic history, images, and files never leave this device."
                        }),
                ),
        )
}
