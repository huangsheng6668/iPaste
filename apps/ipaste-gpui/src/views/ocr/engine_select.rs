//! OCR 引擎选择器：展示三类引擎与云端配置状态（用户显式选择前不发起任何云端传输）。
//!
//! 未接线的引擎置灰并标注「暂未接入」，不响应点击也不参与 Tab。

use std::rc::Rc;

use gpui::{div, prelude::*, px, App, Window};
use ipaste_ocr::types::OcrEngineId;

use crate::theme::{ThemeTokens, CONTROL_RADIUS};
use crate::views::ocr::result_panel::activatable;

/// 引擎选择回调：由窗口层解释并决定是否发起识别。
pub type EngineSelectCallback = Rc<dyn Fn(OcrEngineId, &mut Window, &mut App)>;

/// 已接线的引擎：本地引擎与 OpenAI 兼容端点；Manga-OCR 尚未接入。
pub const WIRED_ENGINES: &[OcrEngineId] = &[OcrEngineId::Local, OcrEngineId::Openai];

/// 选择器内引擎的固定顺序（也是 `focus` 句柄数组的顺序）。
pub const ENGINE_ORDER: [OcrEngineId; 3] =
    [OcrEngineId::Local, OcrEngineId::Manga, OcrEngineId::Openai];

/// 已接线的引擎判定：本地引擎与 OpenAI 兼容端点可用，Manga-OCR 尚未接入。
pub fn engine_is_wired(engine: OcrEngineId) -> bool {
    WIRED_ENGINES.contains(&engine)
}

/// 引擎名称旁的「暂未接入」后缀。
pub fn engine_not_available_suffix(zh: bool) -> &'static str {
    if zh {
        "暂未接入"
    } else {
        "not available"
    }
}

/// 当前界面语言下的「引擎未接入」完整提示。
pub fn engine_not_available_message(zh: bool) -> String {
    if zh {
        "该识别引擎暂未接入，将在后续版本提供".to_string()
    } else {
        "This recognition engine is not available yet and will arrive in a later release"
            .to_string()
    }
}

/// 只做展示的形式（查看器内嵌面板：没有窗口状态与焦点句柄，点击暂不接线）。
/// `enabled` 列出已接线的引擎，其余置灰并显示「暂未接入」。
pub fn render_engine_select_display_only(
    selected: OcrEngineId,
    cloud_configured: bool,
    theme: ThemeTokens,
    enabled: &[OcrEngineId],
    zh: bool,
) -> impl IntoElement {
    render_engine_select(
        selected,
        cloud_configured,
        theme,
        enabled,
        zh,
        // 不提供焦点句柄：选项保持可选外观，但不参与 Tab
        &[],
        None,
        0,
        Rc::new(|_, _, _| {}),
    )
}

/// `enabled` 列出可选的引擎；不在其中的引擎置灰并显示「暂未接入」。
///
/// `focus` 与 [`ENGINE_ORDER`] 对应；可选引擎可聚焦（`first_tab_index` 起按视觉顺序），
/// 聚焦时显示强调色边框，回车或空格触发选择。
#[allow(clippy::too_many_arguments)]
pub fn render_engine_select(
    selected: OcrEngineId,
    cloud_configured: bool,
    theme: ThemeTokens,
    enabled: &[OcrEngineId],
    zh: bool,
    focus: &[gpui::FocusHandle],
    focused: Option<gpui::FocusHandle>,
    first_tab_index: usize,
    on_select: EngineSelectCallback,
) -> impl IntoElement {
    let labels = [
        (OcrEngineId::Local, "Local"),
        (OcrEngineId::Manga, "Manga-OCR"),
        (
            OcrEngineId::Openai,
            if cloud_configured {
                "OpenAI (Ready)"
            } else {
                "OpenAI (Unconfigured)"
            },
        ),
    ];
    let mut tab_index = first_tab_index;
    div().flex().flex_row().items_center().gap(px(6.)).children(
        ENGINE_ORDER.into_iter().enumerate().map(|(index, id)| {
            let label = labels
                .iter()
                .find(|(engine, _)| *engine == id)
                .map(|(_, label)| *label)
                .unwrap_or("OpenAI");
            let active = id == selected;
            let is_enabled = enabled.contains(&id);
            let on_select = Rc::clone(&on_select);
            let chip = div()
                .px(px(8.))
                .py(px(4.))
                .rounded(px(CONTROL_RADIUS))
                .border_1()
                .bg(if active {
                    theme.row_selected
                } else {
                    theme.surface
                })
                .text_size(px(12.))
                .text_color(if active {
                    theme.accent_strong
                } else if is_enabled {
                    theme.text_2
                } else {
                    theme.text_3
                })
                .child(if is_enabled {
                    label.to_string()
                } else {
                    format!("{label} · {}", engine_not_available_suffix(zh))
                });
            if !is_enabled {
                return div()
                    .border_color(if active {
                        theme.accent
                    } else {
                        theme.border_hairline
                    })
                    .child(chip)
                    .into_any_element();
            }
            if focus.get(index).is_none() {
                // 未提供焦点句柄：保持可选外观，仅不可聚焦
                return div()
                    .border_color(if active {
                        theme.accent
                    } else {
                        theme.border_hairline
                    })
                    .child(chip.cursor_pointer())
                    .into_any_element();
            };
            let this_tab = tab_index;
            tab_index += 1;
            activatable(
                chip.cursor_pointer().hover(|s| s.bg(theme.surface_hover)),
                focus[index].clone(),
                this_tab,
                focused.as_ref() == Some(&focus[index]),
                false,
                active,
                theme,
                {
                    let on_select = Rc::clone(&on_select);
                    move |window, cx| on_select(id, window, cx)
                },
                move |window, cx| on_select(id, window, cx),
            )
            .into_any_element()
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_and_cloud_engines_are_wired() {
        assert!(engine_is_wired(OcrEngineId::Local));
        assert!(engine_is_wired(OcrEngineId::Openai));
        assert!(!engine_is_wired(OcrEngineId::Manga));
    }

    #[test]
    fn not_available_suffix_is_localized() {
        assert_eq!(engine_not_available_suffix(true), "暂未接入");
        assert_eq!(engine_not_available_suffix(false), "not available");
    }

    #[test]
    fn not_available_message_names_the_gap_in_both_languages() {
        assert!(engine_not_available_message(true).contains("暂未接入"));
        assert!(engine_not_available_message(false).contains("not available"));
    }
}
