//! 设置：数据与保留分组（保留天数、追加复制超时与本地优先存储说明）。

use gpui::{div, prelude::*, px, IntoElement};
use ipaste_core::model::{AppSettings, Language};

use crate::i18n::PrimaryUiStrings;
use crate::theme::ThemeTokens;
use crate::views::settings::general::{mono_pill, section_header, setting_row, settings_card};

pub fn render_data_section(
    settings: &AppSettings,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
) -> impl IntoElement {
    let zh = matches!(settings.language, Language::System | Language::ZhCn);
    let days_val = if zh {
        format!("{} 天", settings.retention_days)
    } else {
        format!("{} days", settings.retention_days)
    };
    let timeout_val = if zh {
        format!("{} 分钟", settings.append_copy_timeout_minutes)
    } else {
        format!("{} min", settings.append_copy_timeout_minutes)
    };

    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(section_header(
            strings.settings_data,
            if zh {
                "管理本地 SQLite 历史保留周期与追加复制策略"
            } else {
                "Configure local SQLite retention policy and append-copy window"
            },
            theme,
        ))
        .child(
            settings_card(theme)
                .child(setting_row(
                    if zh { "历史保留天数" } else { "History Retention" },
                    if zh {
                        "超期自动清理未收藏的自动捕获记录，分类快照永久保留"
                    } else {
                        "Automatically prune older uncategorized history; saved snapshots are preserved"
                    },
                    mono_pill(&days_val, theme),
                    true,
                    theme,
                ))
                .child(setting_row(
                    if zh { "追加复制自动关闭" } else { "Append Copy Timeout" },
                    if zh {
                        "超过设定分钟无新复制时自动退出追加合并模式"
                    } else {
                        "Auto-exit append copy session after inactivity"
                    },
                    mono_pill(&timeout_val, theme),
                    false,
                    theme,
                )),
        )
}
