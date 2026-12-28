//! OCR 识别结果面板：可滚动只读正文 + 固定底部操作栏（长文本绝不把操作栏挤出窗口）。
//!
//! 本文件只做无状态渲染；状态与副作用运行在 `windows::ocr_result::OcrResultWindow`。

use std::rc::Rc;

use gpui::{
    div, prelude::*, px, App, Context, Div, FocusHandle, FontWeight, IntoElement, KeyDownEvent,
    MouseButton, Rgba, StatefulInteractiveElement, Window,
};
use ipaste_ocr::types::OcrLanguage;

use crate::assets::icon;
use crate::ocr_state::OcrUiState;
use crate::theme::{ThemeTokens, CARD_RADIUS, CONTROL_RADIUS};

/// 结果窗界面文案（系统/中文界面为中文，其余语言为英文）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OcrResultStrings {
    pub title: &'static str,
    pub recognizing: &'static str,
    pub empty: &'static str,
    pub cancelled: &'static str,
    pub cancel: &'static str,
    pub retry: &'static str,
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
            cancelled: "已取消识别",
            cancel: "取消识别",
            retry: "重试",
            copy: "复制",
            close: "关闭",
            open_settings: "打开设置",
        }
    } else {
        OcrResultStrings {
            title: "OCR Result",
            recognizing: "Recognizing…",
            empty: "No text recognized",
            cancelled: "Recognition cancelled",
            cancel: "Cancel",
            retry: "Retry",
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
    Cancel,
    Retry,
    Close,
    OpenSettings,
}

fn primary_action(state: &OcrUiState) -> OcrResultPanelAction {
    if state.recognizing {
        OcrResultPanelAction::Cancel
    } else if state.item_id.is_some() && state.text.is_empty() {
        OcrResultPanelAction::Retry
    } else {
        OcrResultPanelAction::Copy
    }
}

/// 只读结果展示（查看器内嵌面板：无操作栏、不可聚焦）。
pub fn render_result_display(state: &OcrUiState, theme: ThemeTokens) -> impl IntoElement {
    let strings = ocr_result_strings(true);
    let body = if state.recognizing {
        strings.recognizing.to_string()
    } else if state.cancelled {
        strings.cancelled.to_string()
    } else if let Some(ref err) = state.error {
        err.clone()
    } else if state.text.is_empty() {
        strings.empty.to_string()
    } else {
        state.text.clone()
    };
    div()
        .w_full()
        .p(px(10.))
        .rounded(px(CARD_RADIUS))
        .bg(theme.surface)
        .border_1()
        .border_color(theme.border_hairline)
        .text_size(px(13.))
        .text_color(if state.error.is_some() {
            theme.danger
        } else {
            theme.text_1
        })
        .child(body)
}

/// 控件边框颜色：实底按钮聚焦时用与底色形成对比的前景强调色；
/// 其他控件聚焦时用强强调色，未聚焦的选中项用普通强调色。
pub fn focus_border_color(focused: bool, filled: bool, active: bool, theme: &ThemeTokens) -> Rgba {
    if focused {
        if filled {
            theme.on_accent_fill
        } else {
            theme.accent_strong
        }
    } else if active {
        theme.accent
    } else {
        theme.border_hairline
    }
}

/// 让控件可用键盘操作：Tab 可到达，聚焦时显示可见的边框，回车或空格触发。
/// `filled` 必须明确指定：实底主操作不能用与底色相同的边框。
/// `tab_index` 按视觉顺序递增（gpui 按 `isize` 排序 Tab 焦点）。
#[allow(clippy::too_many_arguments)]
pub fn activatable(
    el: Div,
    focus: FocusHandle,
    tab_index: usize,
    focused: bool,
    filled: bool,
    active: bool,
    theme: ThemeTokens,
    on_key: impl Fn(&mut Window, &mut App) + Clone + 'static,
    on_click: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> Div {
    // 句柄由 `cx.focus_handle()` 创建，默认 `tab_stop: false`（gpui `FocusHandle::new`），
    // 而 `TabStopMap::next_inner` 会跳过非 Tab 停靠点：只设 `tab_index` 不够，必须同时标记为
    // Tab 停靠点。`track_focus` 提供句柄后，元素自身的 `tab_index` 不再生效。
    let focus = focus.tab_index(tab_index as isize).tab_stop(true);
    let el = el
        .border_color(focus_border_color(focused, filled, active, &theme))
        .track_focus(&focus)
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            let key = event.keystroke.key.as_str();
            if key.eq_ignore_ascii_case("enter") || key == "space" {
                cx.stop_propagation();
                // 长按不能连续触发操作，尤其不能自动越过模型删除的二次确认。
                if !event.is_held {
                    on_key(window, cx);
                }
            }
        })
        .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
            cx.stop_propagation();
            on_click(window, cx);
        });
    // 阴影是补充提示；可见边框是主提示，不能只靠浅阴影指示焦点。
    if focused {
        el.shadow(theme.shadow_xs())
    } else {
        el
    }
}

/// 结果窗所有可聚焦控件的焦点句柄。Tab 顺序与视觉顺序一致：
/// 引擎（仅已接线）→ 语言 → 打开设置（仅缺模型时）→ 取消、重试或复制 → 关闭。
#[derive(Clone)]
pub struct OcrResultFocusHandles {
    /// 根视图：Esc 关闭。
    pub root: FocusHandle,
    /// 顺序：Local、Manga、Openai（未接线的不参与 Tab）。
    pub engine: [FocusHandle; 3],
    /// 顺序同 [`OcrLanguage::ALL`]。
    pub language: Vec<FocusHandle>,
    /// 顺序：打开设置、当前主操作、关闭。
    pub action: [FocusHandle; 3],
}

impl OcrResultFocusHandles {
    pub fn new(cx: &mut Context<crate::windows::ocr_result::OcrResultWindow>) -> Self {
        Self {
            root: cx.focus_handle(),
            engine: std::array::from_fn(|_| cx.focus_handle()),
            language: OcrLanguage::ALL.iter().map(|_| cx.focus_handle()).collect(),
            action: std::array::from_fn(|_| cx.focus_handle()),
        }
    }

    /// 当前聚焦控件的稳定名称（焦点环渲染与测试共用），例如
    /// `engine-Local` / `language-en` / `open-settings` / `copy` / `close` / `root`。
    pub fn focused_id(
        &self,
        focused: Option<&FocusHandle>,
        state: &OcrUiState,
    ) -> Option<&'static str> {
        let target = focused?;
        const ENGINES: [&str; 3] = ["engine-Local", "engine-Manga", "engine-Openai"];
        let primary = match primary_action(state) {
            OcrResultPanelAction::Cancel => "cancel",
            OcrResultPanelAction::Retry => "retry",
            _ => "copy",
        };
        let actions = ["open-settings", primary, "close"];
        if let Some(i) = self.engine.iter().position(|h| h == target) {
            return Some(ENGINES[i]);
        }
        if let Some(i) = self.language.iter().position(|h| h == target) {
            return Some(OcrLanguage::ALL[i].control_id());
        }
        if let Some(i) = self.action.iter().position(|h| h == target) {
            return Some(actions[i]);
        }
        (target == &self.root).then_some("root")
    }
}

/// 控件名称后缀（与 `OcrLanguage::as_code` 对应，用于焦点句柄名称与元素 id）。
trait ControlId {
    fn control_id(&self) -> &'static str;
}

impl ControlId for OcrLanguage {
    fn control_id(&self) -> &'static str {
        match self {
            OcrLanguage::Auto => "language-auto",
            OcrLanguage::ZhHans => "language-zh-Hans",
            OcrLanguage::ZhHant => "language-zh-Hant",
            OcrLanguage::En => "language-en",
            OcrLanguage::Ja => "language-ja",
        }
    }
}

/// 操作栏按钮的外观与行为（把参数收在一起，避免长参数列表）。
struct ActionButton {
    id: &'static str,
    label: &'static str,
    icon_name: &'static str,
    /// 主操作：强调色实底。
    primary: bool,
    focus: FocusHandle,
    tab_index: usize,
    focused: bool,
    on_action: ResultPanelCallback,
    action: OcrResultPanelAction,
}

fn action_button(button: ActionButton, theme: ThemeTokens) -> impl IntoElement {
    let ActionButton {
        id,
        label,
        icon_name,
        primary,
        focus,
        tab_index,
        focused,
        on_action,
        action,
    } = button;
    let on_key = Rc::clone(&on_action);
    let on_click = Rc::clone(&on_action);
    activatable(
        div()
            .debug_selector(|| id.into())
            .h(px(30.))
            .px(px(12.))
            .rounded(px(CONTROL_RADIUS))
            .cursor_pointer()
            .border_1()
            .bg(if primary {
                theme.accent_fill
            } else {
                theme.surface
            })
            .hover(|s| {
                if primary {
                    s.bg(theme.accent)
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
            .child(label),
        focus,
        tab_index,
        focused,
        primary,
        false,
        theme,
        move |window, cx| on_key(action, window, cx),
        move |window, cx| on_click(action, window, cx),
    )
}

/// `missing_models` 来自类型化的 `OcrError::ModelNotInstalled`（由窗口层记录），
/// 不从错误文案推断；只有它为真时才显示「打开设置」。
#[allow(clippy::too_many_arguments)]
pub fn render_result_panel(
    state: &OcrUiState,
    strings: OcrResultStrings,
    theme: ThemeTokens,
    missing_models: bool,
    focus: &OcrResultFocusHandles,
    focused: Option<FocusHandle>,
    first_tab_index: usize,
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
    } else if state.cancelled {
        strings.cancelled.to_string()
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
    let show_open_settings = !state.recognizing && missing_models;
    // 「打开设置」只在缺模型时渲染：其后的按钮 Tab 序号相应前移，保持连续
    let primary_tab = first_tab_index + usize::from(show_open_settings);
    let button_focus = &focus.action;
    let show_primary = state.item_id.is_some();
    let action = primary_action(state);
    let (id, label, icon_name) = match action {
        OcrResultPanelAction::Cancel => ("ocr-result-cancel", strings.cancel, "x"),
        OcrResultPanelAction::Retry => ("ocr-result-retry", strings.retry, "refresh-cw"),
        _ => ("ocr-result-copy", strings.copy, "copy"),
    };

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
                        ActionButton {
                            id: "ocr-result-open-settings",
                            label: strings.open_settings,
                            icon_name: "settings",
                            primary: false,
                            focus: button_focus[0].clone(),
                            tab_index: first_tab_index,
                            focused: focused.as_ref() == Some(&button_focus[0]),
                            on_action: Rc::clone(&on_action),
                            action: OcrResultPanelAction::OpenSettings,
                        },
                        theme,
                    ))
                })
                .when(show_primary, |row| {
                    row.child(action_button(
                        ActionButton {
                            id,
                            label,
                            icon_name,
                            primary: true,
                            focus: button_focus[1].clone(),
                            tab_index: primary_tab,
                            focused: focused.as_ref() == Some(&button_focus[1]),
                            on_action: Rc::clone(&on_action),
                            action,
                        },
                        theme,
                    ))
                })
                .child(action_button(
                    ActionButton {
                        id: "ocr-result-close",
                        label: strings.close,
                        icon_name: "x",
                        primary: false,
                        focus: button_focus[2].clone(),
                        tab_index: primary_tab + usize::from(show_primary),
                        focused: focused.as_ref() == Some(&button_focus[2]),
                        on_action: Rc::clone(&on_action),
                        action: OcrResultPanelAction::Close,
                    },
                    theme,
                )),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_cover_both_languages() {
        let zh = ocr_result_strings(true);
        let en = ocr_result_strings(false);
        assert_eq!(zh.title, "OCR 结果");
        assert_eq!(zh.copy, "复制");
        assert_eq!(en.copy, "Copy");
        assert_ne!(zh.close, en.close);
    }

    /// 聚焦边框必须取自实际渲染的样式规则；实底按钮尤其不能与底色相同。
    #[test]
    fn focused_controls_show_an_accent_border_in_both_themes() {
        for theme in [ThemeTokens::light(), ThemeTokens::dark()] {
            let chip_idle = focus_border_color(false, false, false, &theme);
            let chip_focused = focus_border_color(true, false, false, &theme);
            let chip_active = focus_border_color(false, false, true, &theme);
            assert_eq!(chip_idle, theme.border_hairline);
            assert_eq!(chip_focused, theme.accent_strong);
            assert_eq!(chip_active, theme.accent);
            assert_eq!(
                focus_border_color(true, false, true, &theme),
                theme.accent_strong
            );
            assert_ne!(chip_focused, chip_idle);

            for active in [false, true] {
                let secondary = focus_border_color(true, false, active, &theme);
                let primary = focus_border_color(true, true, active, &theme);
                assert_eq!(secondary, theme.accent_strong);
                assert_eq!(primary, theme.on_accent_fill);
                assert_ne!(
                    primary, theme.accent_fill,
                    "实底按钮的聚焦边框必须与按钮底色不同"
                );
            }
        }
    }
}
