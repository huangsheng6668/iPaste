//! 设置：系统权限分组（辅助功能与屏幕录制权限独立展示，拒绝时仍保持基本剪贴板历史可用）。

use gpui::{div, prelude::*, px, IntoElement};
use ipaste_core::model::Language;

use crate::i18n::PrimaryUiStrings;
use crate::theme::ThemeTokens;
use crate::views::settings::general::{section_header, setting_row, settings_card, status_pill};

pub fn render_permissions_section(
    accessibility_granted: bool,
    screen_recording_granted: bool,
    language: Language,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
) -> impl IntoElement {
    let zh = matches!(language, Language::System | Language::ZhCn);
    let granted = if zh { "已授权" } else { "Granted" };
    let pending = if zh { "未授权" } else { "Not Granted" };

    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(section_header(
            strings.settings_permissions,
            if zh {
                "辅助功能用于直接回贴目标应用，屏幕录制用于区域截图 OCR；未授权不影响历史管理"
            } else {
                "Accessibility enables direct paste; Screen Recording enables region OCR"
            },
            theme,
        ))
        .child(
            settings_card(theme)
                .child(setting_row(
                    if zh {
                        "辅助功能（直接回贴）"
                    } else {
                        "Accessibility (Direct Paste)"
                    },
                    if zh {
                        "允许 iPaste 向之前聚焦的应用发送粘贴按键"
                    } else {
                        "Allow iPaste to paste selected clips into the previously focused app"
                    },
                    status_pill(
                        if accessibility_granted {
                            granted
                        } else {
                            pending
                        },
                        accessibility_granted,
                        theme,
                    ),
                    true,
                    theme,
                ))
                .child(setting_row(
                    if zh {
                        "屏幕录制（截图 OCR）"
                    } else {
                        "Screen Recording (Screenshot OCR)"
                    },
                    if zh {
                        "允许截取多显示器画面进行本地或云端文字识别"
                    } else {
                        "Capture display frames for local or cloud OCR extraction"
                    },
                    status_pill(
                        if screen_recording_granted {
                            granted
                        } else {
                            pending
                        },
                        screen_recording_granted,
                        theme,
                    ),
                    false,
                    theme,
                )),
        )
}
