//! OCR 语言选择器：保留五种识别语言选项（auto / zh-Hans / zh-Hant / en / ja）。
//!
//! 无回调的 [`render_language_select`] 只做展示；需要点击切换时用
//! [`render_language_select_with`]，回调由窗口层接线。

use std::rc::Rc;

use gpui::{div, prelude::*, px, App, IntoElement, MouseButton, SharedString, Window};
use ipaste_ocr::types::OcrLanguage;

use crate::theme::{ThemeTokens, CONTROL_RADIUS};

/// 语言选择回调：由窗口层解释并重跑识别。
pub type LanguageSelectCallback = Rc<dyn Fn(OcrLanguage, &mut Window, &mut App)>;

pub fn render_language_select(selected: OcrLanguage, theme: ThemeTokens) -> impl IntoElement {
    render_language_select_with(selected, theme, Rc::new(|_, _, _| {}))
}

pub fn render_language_select_with(
    selected: OcrLanguage,
    theme: ThemeTokens,
    on_select: LanguageSelectCallback,
) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(4.))
        .children(OcrLanguage::ALL.into_iter().map(|lang| {
            let active = lang == selected;
            let on_select = Rc::clone(&on_select);
            div()
                .id(SharedString::from(format!(
                    "ocr-language-{}",
                    lang.as_code()
                )))
                .px(px(7.))
                .py(px(3.))
                .rounded(px(CONTROL_RADIUS))
                .cursor_pointer()
                .border_1()
                .border_color(if active {
                    theme.accent
                } else {
                    theme.border_hairline
                })
                .bg(if active {
                    theme.row_selected
                } else {
                    theme.surface
                })
                .hover(|s| s.bg(theme.surface_hover))
                .text_size(px(11.))
                .text_color(if active {
                    theme.accent_strong
                } else {
                    theme.text_2
                })
                .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
                    cx.stop_propagation();
                    on_select(lang, window, cx);
                })
                .child(lang.as_code())
        }))
}
