//! 设置：快捷键分组（支持点击录制主面板与截图 OCR 全局快捷键、恢复默认与冲突校验）。

use gpui::{div, prelude::*, px, App, FontWeight, IntoElement, KeyDownEvent, MouseButton, Window};
use ipaste_core::model::{AppSettings, Language};
use ipaste_core::util::clean_shortcut_portable;

use crate::i18n::PrimaryUiStrings;
use crate::theme::{mono_font_family, ThemeTokens, CARD_RADIUS, CONTROL_RADIUS};
use crate::views::settings::general::{
    action_btn, feedback_banner, section_header, settings_card, stacked_setting_row, BtnStyle,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutTarget {
    Panel,
    Ocr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutsAction {
    StartRecording(ShortcutTarget),
    CancelRecording,
    RestoreDefault(ShortcutTarget),
    Save(ShortcutTarget),
}

pub struct ShortcutsView<'a> {
    pub panel_draft: &'a str,
    pub ocr_draft: &'a str,
    pub recording: Option<ShortcutTarget>,
    pub feedback: Option<&'a (bool, String)>,
}

/// 将 GPUI `KeyDownEvent` 转换为规范的跨平台快捷键字符串（如 `CommandOrControl+Shift+V`）。
/// 纯修饰键或缺少修饰键的按键返回 `None`。
pub fn format_recorded_keystroke(ev: &KeyDownEvent) -> Option<String> {
    let raw_key = ev.keystroke.key.trim();
    if raw_key.is_empty() {
        return None;
    }
    let key_lower = raw_key.to_ascii_lowercase();
    // 忽略孤立修饰键与 Escape（Escape 用于退出录制态）
    if matches!(
        key_lower.as_str(),
        "control"
            | "ctrl"
            | "shift"
            | "alt"
            | "option"
            | "meta"
            | "super"
            | "platform"
            | "command"
            | "cmd"
            | "win"
            | "windows"
            | "function"
            | "fn"
            | "capslock"
            | "numlock"
            | "scrolllock"
            | "escape"
            | "esc"
    ) {
        return None;
    }

    let mods = &ev.keystroke.modifiers;
    let mut parts: Vec<&str> = Vec::new();
    #[cfg(target_os = "macos")]
    {
        if mods.platform {
            parts.push("CommandOrControl");
        }
        if mods.control {
            parts.push("Control");
        }
        if mods.alt {
            parts.push("Alt");
        }
        if mods.shift {
            parts.push("Shift");
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        if mods.control {
            parts.push("CommandOrControl");
        }
        if mods.platform {
            parts.push("Super");
        }
        if mods.alt {
            parts.push("Alt");
        }
        if mods.shift {
            parts.push("Shift");
        }
    }

    if parts.is_empty() {
        return None;
    }

    let main_key = normalize_main_key(&key_lower)?;
    let mut combined = parts.join("+");
    combined.push('+');
    combined.push_str(&main_key);
    clean_shortcut_portable(combined).ok()
}

fn normalize_main_key(key_lower: &str) -> Option<String> {
    if key_lower.len() == 1 {
        let ch = key_lower.chars().next()?;
        if ch.is_ascii_alphabetic() {
            return Some(ch.to_ascii_uppercase().to_string());
        }
        if ch.is_ascii_digit() {
            return Some(ch.to_string());
        }
    }
    if let Some(num) = key_lower.strip_prefix('f') {
        if let Ok(n) = num.parse::<u8>() {
            if (1..=24).contains(&n) {
                return Some(format!("F{n}"));
            }
        }
    }
    let mapped = match key_lower {
        " " | "space" | "spacebar" => "Space",
        "enter" | "return" => "Enter",
        "tab" => "Tab",
        "backspace" => "Backspace",
        "delete" => "Delete",
        "home" => "Home",
        "end" => "End",
        "pageup" => "PageUp",
        "pagedown" => "PageDown",
        "insert" => "Insert",
        "up" | "arrowup" => "Up",
        "down" | "arrowdown" => "Down",
        "left" | "arrowleft" => "Left",
        "right" | "arrowright" => "Right",
        "," | "comma" => "Comma",
        "." | "period" => "Period",
        "/" | "slash" => "Slash",
        ";" | "semicolon" => "Semicolon",
        "'" | "quote" => "Quote",
        "[" | "bracketleft" => "BracketLeft",
        "]" | "bracketright" => "BracketRight",
        "\\" | "backslash" => "Backslash",
        "-" | "minus" => "Minus",
        "=" | "equal" => "Equal",
        "`" | "backquote" => "Backquote",
        _ => return None,
    };
    Some(mapped.to_string())
}

pub fn render_shortcuts_section(
    settings: &AppSettings,
    view: ShortcutsView<'_>,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
    on_action: impl Fn(ShortcutsAction, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let zh = matches!(settings.language, Language::System | Language::ZhCn);

    let panel_ctrl = shortcut_editor_row(
        ShortcutTarget::Panel,
        view.panel_draft,
        &settings.shortcut,
        view.recording == Some(ShortcutTarget::Panel),
        zh,
        theme,
        on_action.clone(),
    );

    let ocr_ctrl = shortcut_editor_row(
        ShortcutTarget::Ocr,
        view.ocr_draft,
        &settings.ocr_shortcut,
        view.recording == Some(ShortcutTarget::Ocr),
        zh,
        theme,
        on_action,
    );

    let panel_cheat_sheet = div()
        .w_full()
        .rounded(px(CARD_RADIUS))
        .border_1()
        .border_color(theme.border_hairline)
        .bg(theme.surface_inset)
        .p(px(12.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_2)
                .child(if zh {
                    "面板内置操作键"
                } else {
                    "Built-in Panel Keys"
                }),
        )
        .child(cheat_row(
            "↑ / ↓",
            if zh {
                "上下切换剪贴板记录"
            } else {
                "Move selection"
            },
            theme,
        ))
        .child(cheat_row(
            "Enter",
            if zh {
                "粘贴选中记录到原应用"
            } else {
                "Paste selected clip"
            },
            theme,
        ))
        .child(cheat_row(
            "Backspace / Delete",
            if zh {
                "删除选中记录（搜索框为空或焦点在列表时）"
            } else {
                "Delete selected clip"
            },
            theme,
        ))
        .child(cheat_row(
            "Space",
            if zh {
                "在查看器中放大预览 / 提取 OCR"
            } else {
                "Open clip viewer / OCR"
            },
            theme,
        ))
        .child(cheat_row(
            if cfg!(target_os = "macos") {
                "⌘+C / ⌘+F / Esc"
            } else {
                "Ctrl+C / Ctrl+F / Esc"
            },
            if zh {
                "复制 / 聚焦搜索 / 清空并关闭"
            } else {
                "Copy / Focus search / Clear or hide"
            },
            theme,
        ));

    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(section_header(
            strings.settings_shortcuts,
            if zh {
                "点击键帽区域即可录制新的组合键（需包含 Ctrl / Cmd / Alt / Shift），录制后点击「保存」生效"
            } else {
                "Click a shortcut pill to record a new key combo, then click Save to register"
            },
            theme,
        ))
        .child(
            settings_card(theme)
                .child(stacked_setting_row(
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
                    panel_ctrl,
                    true,
                    theme,
                ))
                .child(stacked_setting_row(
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
                    ocr_ctrl,
                    false,
                    theme,
                )),
        )
        .child(feedback_banner(view.feedback, theme))
        .child(panel_cheat_sheet)
}

fn shortcut_editor_row(
    target: ShortcutTarget,
    draft: &str,
    saved: &str,
    is_recording: bool,
    zh: bool,
    theme: ThemeTokens,
    on_action: impl Fn(ShortcutsAction, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let dirty = draft != saved;
    let on_box = on_action.clone();
    let on_rec = on_action.clone();
    let on_def = on_action.clone();
    let on_save = on_action;

    let recorder_box = div()
        .flex_1()
        .min_w_0()
        .h(px(32.))
        .px(px(10.))
        .rounded(px(CONTROL_RADIUS))
        .border_1()
        .border_color(if is_recording {
            theme.accent
        } else if dirty {
            theme.border_accent
        } else {
            theme.border_hairline
        })
        .bg(if is_recording {
            theme.accent_soft
        } else {
            theme.surface_inset
        })
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
            cx.stop_propagation();
            if is_recording {
                on_box(ShortcutsAction::CancelRecording, window, cx);
            } else {
                on_box(ShortcutsAction::StartRecording(target), window, cx);
            }
        })
        .child(if is_recording {
            div()
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.accent_strong)
                .child(if zh {
                    "请按下新的组合键…（Esc 取消）"
                } else {
                    "Press new shortcut… (Esc to cancel)"
                })
                .into_any_element()
        } else {
            shortcut_keycaps(draft, theme).into_any_element()
        })
        .when(!is_recording && dirty, |el| {
            el.child(
                div()
                    .px(px(5.))
                    .py(px(1.))
                    .rounded(px(4.))
                    .bg(theme.warning_soft)
                    .text_size(px(10.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.warning_text)
                    .child(if zh { "未保存" } else { "Unsaved" }),
            )
        });

    div()
        .w_full()
        .flex()
        .items_center()
        .gap(px(6.))
        .child(recorder_box)
        .child(action_btn(
            if is_recording {
                if zh {
                    "取消"
                } else {
                    "Cancel"
                }
            } else if zh {
                "录制"
            } else {
                "Record"
            },
            None,
            BtnStyle::Secondary,
            theme,
            move |w, cx| {
                if is_recording {
                    on_rec(ShortcutsAction::CancelRecording, w, cx);
                } else {
                    on_rec(ShortcutsAction::StartRecording(target), w, cx);
                }
            },
        ))
        .child(action_btn(
            if zh { "默认" } else { "Default" },
            None,
            BtnStyle::Secondary,
            theme,
            move |w, cx| on_def(ShortcutsAction::RestoreDefault(target), w, cx),
        ))
        .child(action_btn(
            if zh { "保存" } else { "Save" },
            Some("save"),
            if dirty {
                BtnStyle::Primary
            } else {
                BtnStyle::Secondary
            },
            theme,
            move |w, cx| on_save(ShortcutsAction::Save(target), w, cx),
        ))
}

fn cheat_row(keys: &str, desc: &str, theme: ThemeTokens) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(
            div()
                .font_family(mono_font_family())
                .text_size(px(10.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_1)
                .child(keys.to_string()),
        )
        .child(
            div()
                .text_size(px(11.))
                .text_color(theme.text_3)
                .child(desc.to_string()),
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
            "Control" => "Ctrl".to_string(),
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
                .bg(theme.surface)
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

#[cfg(test)]
mod tests {
    use gpui::{Keystroke, Modifiers};

    use super::*;

    fn mk_key_down(key: &str, modifiers: Modifiers) -> KeyDownEvent {
        KeyDownEvent {
            keystroke: Keystroke {
                modifiers,
                key: key.to_string(),
                key_char: None,
            },
            is_held: false,
        }
    }

    #[test]
    fn format_recorded_keystroke_normalizes_valid_combos_and_rejects_invalid() {
        let primary_mods = Modifiers {
            control: !cfg!(target_os = "macos"),
            platform: cfg!(target_os = "macos"),
            shift: true,
            ..Default::default()
        };
        assert_eq!(
            format_recorded_keystroke(&mk_key_down("v", primary_mods)).as_deref(),
            Some("CommandOrControl+Shift+V")
        );

        let alt_mods = Modifiers {
            alt: true,
            ..Default::default()
        };
        assert_eq!(
            format_recorded_keystroke(&mk_key_down("space", alt_mods)).as_deref(),
            Some("Alt+Space")
        );

        let ctrl_only = Modifiers {
            control: !cfg!(target_os = "macos"),
            platform: cfg!(target_os = "macos"),
            ..Default::default()
        };
        assert_eq!(
            format_recorded_keystroke(&mk_key_down("f5", ctrl_only)).as_deref(),
            Some("CommandOrControl+F5")
        );

        assert_eq!(
            format_recorded_keystroke(&mk_key_down("control", ctrl_only)),
            None
        );
        assert_eq!(
            format_recorded_keystroke(&mk_key_down(
                "shift",
                Modifiers {
                    shift: true,
                    ..Default::default()
                }
            )),
            None
        );
        assert_eq!(
            format_recorded_keystroke(&mk_key_down("v", Modifiers::default())),
            None
        );
        assert_eq!(
            format_recorded_keystroke(&mk_key_down("escape", ctrl_only)),
            None
        );
    }
}
