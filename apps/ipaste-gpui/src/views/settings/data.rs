//! 设置：数据与保留分组（保留天数与追加复制超时支持预设点选与自定义数值输入，附本地存储统计）。

use gpui::{div, prelude::*, px, App, Entity, FontWeight, IntoElement, Window};
use ipaste_core::model::{AppSettings, Language};
use ipaste_core::util::{
    APPEND_COPY_TIMEOUT_MAX_MINUTES, APPEND_COPY_TIMEOUT_MIN_MINUTES, APPEND_COPY_TIMEOUT_OPTIONS,
    RETENTION_MAX_DAYS, RETENTION_MIN_DAYS, RETENTION_OPTIONS,
};

use crate::i18n::PrimaryUiStrings;
use crate::text_input::TextInputWindow;
use crate::theme::{mono_font_family, ThemeTokens, CARD_RADIUS};
use crate::views::settings::general::{
    action_btn, feedback_banner, input_box, section_header, segmented_btn, segmented_track,
    settings_card, stacked_setting_row, BtnStyle,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StorageStats {
    pub total_clips: usize,
    pub text_clips: usize,
    pub image_clips: usize,
    pub category_count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataAction {
    SetRetentionDays(i64),
    ApplyCustomRetention,
    SetAppendTimeout(i64),
    ApplyCustomTimeout,
}

pub struct DataFormView<'a> {
    pub retention_input: Entity<TextInputWindow>,
    pub retention_focused: bool,
    pub timeout_input: Entity<TextInputWindow>,
    pub timeout_focused: bool,
    pub stats: StorageStats,
    pub feedback: Option<&'a (bool, String)>,
}

pub fn render_data_section(
    settings: &AppSettings,
    form: DataFormView<'_>,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
    on_action: impl Fn(DataAction, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let zh = matches!(settings.language, Language::System | Language::ZhCn);

    let mut retention_presets = segmented_track(theme);
    for days in RETENTION_OPTIONS {
        let cb = on_action.clone();
        let label = if zh {
            format!("{days} 天")
        } else {
            format!("{days}d")
        };
        retention_presets = retention_presets.child(segmented_btn(
            label,
            settings.retention_days == days,
            theme,
            move |w, cx| cb(DataAction::SetRetentionDays(days), w, cx),
        ));
    }

    let on_apply_ret = on_action.clone();
    let retention_control = div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(div().flex().items_center().child(retention_presets))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.text_3)
                        .child(if zh {
                            format!("自定义（{RETENTION_MIN_DAYS}–{RETENTION_MAX_DAYS} 天）：")
                        } else {
                            format!("Custom ({RETENTION_MIN_DAYS}–{RETENTION_MAX_DAYS} d):")
                        }),
                )
                .child(input_box(
                    form.retention_input,
                    form.retention_focused,
                    Some(84.0),
                    theme,
                ))
                .child(action_btn(
                    if zh { "应用" } else { "Apply" },
                    Some("check"),
                    BtnStyle::Primary,
                    theme,
                    move |w, cx| on_apply_ret(DataAction::ApplyCustomRetention, w, cx),
                )),
        );

    let mut timeout_presets = segmented_track(theme);
    for mins in APPEND_COPY_TIMEOUT_OPTIONS {
        let cb = on_action.clone();
        let label = if zh {
            format!("{mins} 分")
        } else {
            format!("{mins}m")
        };
        timeout_presets = timeout_presets.child(segmented_btn(
            label,
            settings.append_copy_timeout_minutes == mins,
            theme,
            move |w, cx| cb(DataAction::SetAppendTimeout(mins), w, cx),
        ));
    }

    let on_apply_timeout = on_action;
    let timeout_control = div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(div().flex().items_center().child(timeout_presets))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.text_3)
                        .child(if zh {
                            format!(
                                "自定义（{APPEND_COPY_TIMEOUT_MIN_MINUTES}–{APPEND_COPY_TIMEOUT_MAX_MINUTES} 分钟）："
                            )
                        } else {
                            format!(
                                "Custom ({APPEND_COPY_TIMEOUT_MIN_MINUTES}–{APPEND_COPY_TIMEOUT_MAX_MINUTES} min):"
                            )
                        }),
                )
                .child(input_box(
                    form.timeout_input,
                    form.timeout_focused,
                    Some(84.0),
                    theme,
                ))
                .child(action_btn(
                    if zh { "应用" } else { "Apply" },
                    Some("check"),
                    BtnStyle::Primary,
                    theme,
                    move |w, cx| on_apply_timeout(DataAction::ApplyCustomTimeout, w, cx),
                )),
        );

    let stats_card = div()
        .w_full()
        .rounded(px(CARD_RADIUS))
        .border_1()
        .border_color(theme.border_hairline)
        .bg(theme.surface_inset)
        .p(px(12.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_2)
                .child(if zh {
                    "本地 SQLite 存储概览"
                } else {
                    "Local SQLite Overview"
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(stat_tile(
                    if zh { "总历史" } else { "Total" },
                    form.stats.total_clips,
                    theme,
                ))
                .child(stat_tile(
                    if zh { "文本" } else { "Text" },
                    form.stats.text_clips,
                    theme,
                ))
                .child(stat_tile(
                    if zh { "图片" } else { "Images" },
                    form.stats.image_clips,
                    theme,
                ))
                .child(stat_tile(
                    if zh { "分类" } else { "Categories" },
                    form.stats.category_count,
                    theme,
                )),
        )
        .child(
            div()
                .text_size(px(10.5))
                .text_color(theme.text_3)
                .child(if zh {
                    "分类快照与自动历史独立存储，到期清理不会影响已收藏分类内容。"
                } else {
                    "Category snapshots are stored independently and preserved across history pruning."
                }),
        );

    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(section_header(
            strings.settings_data,
            if zh {
                "管理本地 SQLite 历史保留周期与追加复制超时，支持预设快选或手动输入"
            } else {
                "Configure local SQLite retention policy and append-copy window"
            },
            theme,
        ))
        .child(
            settings_card(theme)
                .child(stacked_setting_row(
                    if zh {
                        "历史保留天数"
                    } else {
                        "History Retention"
                    },
                    if zh {
                        "超期自动清理未收藏的自动捕获记录，分类快照永久保留"
                    } else {
                        "Automatically prune older uncategorized history; saved snapshots are preserved"
                    },
                    retention_control,
                    true,
                    theme,
                ))
                .child(stacked_setting_row(
                    if zh {
                        "追加复制自动关闭"
                    } else {
                        "Append Copy Timeout"
                    },
                    if zh {
                        "超过设定分钟无新复制时自动退出追加合并模式"
                    } else {
                        "Auto-exit append copy session after inactivity"
                    },
                    timeout_control,
                    false,
                    theme,
                )),
        )
        .child(feedback_banner(form.feedback, theme))
        .child(stats_card)
}

fn stat_tile(label: &str, value: usize, theme: ThemeTokens) -> impl IntoElement {
    div()
        .flex_1()
        .min_w_0()
        .px(px(10.))
        .py(px(7.))
        .rounded(px(6.))
        .border_1()
        .border_color(theme.border_hairline)
        .bg(theme.surface)
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .font_family(mono_font_family())
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_1)
                .child(value.to_string()),
        )
        .child(
            div()
                .text_size(px(10.5))
                .text_color(theme.text_3)
                .child(label.to_string()),
        )
}
