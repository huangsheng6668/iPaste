//! OCR 识别结果面板：可滚动只读正文 + 固定底部操作栏（长文本绝不把操作栏挤出窗口）。
//!
//! 本文件只做无状态渲染；状态与副作用运行在 `windows::ocr_result::OcrResultWindow`。

use std::rc::Rc;

use gpui::{div, prelude::*, px, App, FontWeight, IntoElement, MouseButton, SharedString, Window};

use crate::assets::icon;
use crate::ocr_state::OcrUiState;
use crate::theme::{ThemeTokens, CARD_RADIUS, CONTROL_RADIUS};

/// 结果窗界面文案（系统/中文界面为中文，其余语言为英文）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OcrResultStrings {
    pub title: &'static str,
    pub recognizing: &'static str,
    pub empty: &'static str,
    pub copy: &'static str,
    pub close: &'static str,
    pub open_settings: &'static str,
}

pub fn ocr_result_strings(zh: bool) -> OcrResultStrings {
    if zh {
        OcrResultStrings {
            title: "OCR 结果",
            recognizing: "识别中…",
            empty: "未识别到文字",
            copy: "复制",
            close: "关闭",
            open_settings: "打开设置",
        }
    } else {
        OcrResultStrings {
            title: "OCR Result",
            recognizing: "Recognizing…",
            empty: "No text recognized",
            copy: "Copy",
            close: "Close",
            open_settings: "Open Settings",
        }
    }
}

/// 面板动作回调：由窗口层解释并运行副作用。
pub type ResultPanelCallback = Rc<dyn Fn(OcrResultPanelAction, &mut Window, &mut App)>;

/// 面板动作（由窗口层解释并运行副作用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OcrResultPanelAction {
    Copy,
    Close,
    OpenSettings,
}

/// 错误是否为「本地模型未安装」——此时才显示「打开设置」。
pub fn is_missing_models_error(message: &str) -> bool {
    message.contains("模型未安装")
        || (message.to_ascii_lowercase().contains("model")
            && message.to_ascii_lowercase().contains("installed"))
}

fn action_button(
    id: &'static str,
    label: &'static str,
    icon_name: &'static str,
    primary: bool,
    theme: ThemeTokens,
    on_action: ResultPanelCallback,
    action: OcrResultPanelAction,
) -> impl IntoElement {
    let on_action = on_action.clone();
    div()
        .id(SharedString::from(id))
        .debug_selector(|| id.into())
        .h(px(30.))
        .px(px(12.))
        .rounded(px(CONTROL_RADIUS))
        .cursor_pointer()
        .border_1()
        .border_color(if primary {
            theme.accent_fill
        } else {
            theme.border_hairline
        })
        .bg(if primary {
            theme.accent_fill
        } else {
            theme.surface
        })
        .hover(|s| {
            if primary {
                s.border_color(theme.accent)
            } else {
                s.bg(theme.surface_hover)
            }
        })
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(if primary {
            theme.on_accent_fill
        } else {
            theme.text_2
        })
        .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
            cx.stop_propagation();
            on_action(action, window, cx);
        })
        .flex()
        .items_center()
        .gap(px(5.))
        .child(icon(
            icon_name,
            12.5,
            if primary {
                theme.on_accent_fill
            } else {
                theme.text_2
            },
        ))
        .child(label)
}

/// 结果窗正文与底部操作栏。`collapsed` 时只显示一行提示，不出操作栏。
pub fn render_result_panel(
    state: &OcrUiState,
    strings: OcrResultStrings,
    theme: ThemeTokens,
    on_action: ResultPanelCallback,
) -> impl IntoElement {
    if state.collapsed {
        return div()
            .w_full()
            .px(px(10.))
            .py(px(6.))
            .bg(theme.surface)
            .border_t_1()
            .border_color(theme.border_hairline)
            .text_size(px(12.))
            .text_color(theme.text_2)
            .child("OCR Panel (Collapsed)")
            .into_any_element();
    }

    let is_error = state.error.is_some();
    let body = if state.recognizing {
        strings.recognizing.to_string()
    } else if let Some(ref err) = state.error {
        err.clone()
    } else if state.text.is_empty() {
        strings.empty.to_string()
    } else {
        state.text.clone()
    };
    // 错误态正文用危险色；识别中/空结果用弱化色；正常文本用主文本色
    let body_color = if is_error && !state.recognizing {
        theme.danger
    } else if state.recognizing || state.text.is_empty() {
        theme.text_2
    } else {
        theme.text_1
    };
    let show_open_settings =
        !state.recognizing && state.error.as_deref().is_some_and(is_missing_models_error);

    div()
        .w_full()
        .min_h_0()
        .flex_1()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            // 只读正文：自身滚动，长文本只压缩本区域而不撑开窗口
            div()
                .flex_1()
                .min_h_0()
                .id("ocr-result-text")
                .overflow_y_scroll()
                .debug_selector(|| "ocr-result-text".into())
                .p(px(10.))
                .rounded(px(CARD_RADIUS))
                .bg(theme.surface)
                .border_1()
                .border_color(theme.border_hairline)
                .text_size(px(13.))
                .line_height(px(20.))
                .text_color(body_color)
                .child(body),
        )
        .child(
            // 底部操作栏：不参与收缩
            div()
                .w_full()
                .flex_none()
                .debug_selector(|| "ocr-result-actions".into())
                .flex()
                .items_center()
                .justify_end()
                .gap(px(8.))
                .when(show_open_settings, |row| {
                    row.child(action_button(
                        "ocr-result-open-settings",
                        strings.open_settings,
                        "settings",
                        false,
                        theme,
                        Rc::clone(&on_action),
                        OcrResultPanelAction::OpenSettings,
                    ))
                })
                .child(action_button(
                    "ocr-result-copy",
                    strings.copy,
                    "copy",
                    true,
                    theme,
                    Rc::clone(&on_action),
                    OcrResultPanelAction::Copy,
                ))
                .child(action_button(
                    "ocr-result-close",
                    strings.close,
                    "x",
                    false,
                    theme,
                    Rc::clone(&on_action),
                    OcrResultPanelAction::Close,
                )),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_missing_model_errors_offer_settings() {
        assert!(is_missing_models_error(
            "本地 OCR 模型未安装，请先在设置中下载"
        ));
        assert!(is_missing_models_error("OCR model not installed"));
        assert!(!is_missing_models_error("OCR 任务已取消"));
        assert!(!is_missing_models_error(
            "当前平台不支持该 OCR 引擎：paddle"
        ));
    }

    #[test]
    fn strings_cover_both_languages() {
        let zh = ocr_result_strings(true);
        let en = ocr_result_strings(false);
        assert_eq!(zh.title, "OCR 结果");
        assert_eq!(zh.copy, "复制");
        assert_eq!(en.copy, "Copy");
        assert_ne!(zh.close, en.close);
    }
}
