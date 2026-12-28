//! OCR 语言选择器：保留五种识别语言选项（auto / zh-Hans / zh-Hant / en / ja）。
//!
//! 无焦点的 [`render_language_select`] 只做展示（查看器内嵌面板用）；结果窗用
//! [`render_language_select_with`]，每个选项可聚焦，回车或空格触发选择。

use std::rc::Rc;

use gpui::{div, prelude::*, px, App, Window};
use ipaste_ocr::types::OcrLanguage;

use crate::theme::{ThemeTokens, CONTROL_RADIUS};
use crate::views::ocr::result_panel::activatable;

/// 语言选择回调：由窗口层解释并重跑识别。
pub type LanguageSelectCallback = Rc<dyn Fn(OcrLanguage, &mut Window, &mut App)>;

/// 展示形式：不可聚焦、不响应点击。
pub fn render_language_select(selected: OcrLanguage, theme: ThemeTokens) -> impl IntoElement {
    render_language_select_with(selected, theme, None, None, 0, Rc::new(|_, _, _| {}))
}

/// 可交互形式。`focus` 顺序同 [`OcrLanguage::ALL`]；为 `None` 时所有选项只做展示。
pub fn render_language_select_with(
    selected: OcrLanguage,
    theme: ThemeTokens,
    focus: Option<&[gpui::FocusHandle]>,
    focused: Option<gpui::FocusHandle>,
    first_tab_index: usize,
    on_select: LanguageSelectCallback,
) -> impl IntoElement {
    let row = div().flex().flex_wrap().items_center().gap(px(4.));
    row.children(
        OcrLanguage::ALL
            .into_iter()
            .enumerate()
            .map(|(index, lang)| {
                let active = lang == selected;
                let on_select = Rc::clone(&on_select);
                let handle = focus.and_then(|handles| handles.get(index));
                let focused = handle.is_some_and(|handle| focused.as_ref() == Some(handle));
                let chip = div()
                    .debug_selector(move || format!("language-{}", lang.as_code()))
                    .flex_none()
                    .whitespace_nowrap()
                    .px(px(7.))
                    .py(px(3.))
                    .rounded(px(CONTROL_RADIUS))
                    .border_1()
                    .bg(if active {
                        theme.row_selected
                    } else {
                        theme.surface
                    })
                    .text_size(px(11.))
                    .text_color(if active {
                        theme.accent_strong
                    } else {
                        theme.text_2
                    })
                    .child(lang.as_code());
                let Some(handle) = handle else {
                    return div()
                        .border_color(if active {
                            theme.accent
                        } else {
                            theme.border_hairline
                        })
                        .child(chip)
                        .into_any_element();
                };
                activatable(
                    chip.cursor_pointer().hover(|s| s.bg(theme.surface_hover)),
                    handle.clone(),
                    first_tab_index + index,
                    focused,
                    false,
                    active,
                    theme,
                    {
                        let on_select = Rc::clone(&on_select);
                        move |window, cx| on_select(lang, window, cx)
                    },
                    move |window, cx| on_select(lang, window, cx),
                )
                .into_any_element()
            }),
    )
}
