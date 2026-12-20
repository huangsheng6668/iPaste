//! 设置：快捷键分组（主面板与截图 OCR 全局快捷键，以物理等宽键帽渲染）。

use gpui::{div, prelude::*, px, FontWeight, IntoElement};
use ipaste_core::model::{AppSettings, Language};

use crate::i18n::PrimaryUiStrings;
use crate::theme::{mono_font_family, ThemeTokens};
use crate::views::settings::general::{section_header, setting_row, settings_card};

pub fn render_shortcuts_section(
    settings: &AppSettings,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
) -> impl IntoElement {
    let zh = matches!(settings.language, Language::System | Language::ZhCn);
    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(section_header(
            strings.settings_shortcuts,
            if zh {
                "全局热键唤起剪贴板面板与全屏选区 OCR"
            } else {
                "Global hotkeys for opening the panel and capturing screen OCR"
            },
            theme,
        ))
        .child(
            settings_card(theme)
                .child(setting_row(
                    if zh {
                        "主面板唤起快捷键"
                    } else {
                        "Main Panel Shortcut"
                    },
                    if zh {
                        "在任意应用中快速呼出浮动剪贴板面板"
                    } else {
                        "Toggle the floating clipboard ledger from any app"
                    },
                    shortcut_keycaps(&settings.shortcut, theme),
                    true,
                    theme,
                ))
                .child(setting_row(
                    if zh {
                        "截图 OCR 快捷键"
                    } else {
                        "Screenshot OCR Shortcut"
                    },
                    if zh {
                        "冻结屏幕并框选区域自动识别文本"
                    } else {
                        "Freeze displays, drag to select region, and extract text"
                    },
                    shortcut_keycaps(&settings.ocr_shortcut, theme),
                    false,
                    theme,
                )),
        )
}

fn shortcut_keycaps(raw: &str, theme: ThemeTokens) -> impl IntoElement {
    let parts: Vec<String> = raw
        .split('+')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|token| match token {
            "CommandOrControl" => {
                #[cfg(target_os = "macos")]
                {
                    "⌘".to_string()
                }
                #[cfg(not(target_os = "macos"))]
                {
                    "Ctrl".to_string()
                }
            }
            other => other.to_string(),
        })
        .collect();

    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .children(parts.into_iter().map(|cap| {
            div()
                .h(px(22.))
                .px(px(7.))
                .rounded(px(4.))
                .border_1()
                .border_color(theme.border_strong)
                .bg(theme.surface_inset)
                .flex()
                .items_center()
                .justify_center()
                .font_family(mono_font_family())
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_1)
                .child(cap)
        }))
}
