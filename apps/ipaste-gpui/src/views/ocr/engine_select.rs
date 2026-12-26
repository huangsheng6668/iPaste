//! OCR 引擎选择器：展示三类引擎与云端配置状态（用户显式选择前不发起任何云端传输）。
//!
//! 未接线的引擎置灰并标注「暂未接入」，且不响应点击。

use std::rc::Rc;

use gpui::{div, prelude::*, px, App, MouseButton, SharedString, Window};
use ipaste_ocr::types::OcrEngineId;

use crate::theme::{ThemeTokens, CONTROL_RADIUS};

/// 引擎选择回调：由窗口层解释并决定是否发起识别。
pub type EngineSelectCallback = Rc<dyn Fn(OcrEngineId, &mut Window, &mut App)>;

/// 本切片已接线的引擎：仅本地引擎；Manga-OCR 与 OpenAI 兼容端点尚未接入。
/// 作为 `render_engine_select` 的 `enabled` 参数传入。
pub const WIRED_ENGINES: &[OcrEngineId] = &[OcrEngineId::Local];

pub fn engine_is_wired(engine: OcrEngineId) -> bool {
    matches!(engine, OcrEngineId::Local)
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

/// `enabled` 列出可选的引擎；不在其中的引擎置灰并显示「暂未接入」。
pub fn render_engine_select(
    selected: OcrEngineId,
    cloud_configured: bool,
    theme: ThemeTokens,
    enabled: &[OcrEngineId],
    on_select: EngineSelectCallback,
) -> impl IntoElement {
    let engines = [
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
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .children(engines.into_iter().map(|(id, label)| {
            let active = id == selected;
            let enabled = enabled.contains(&id);
            let on_select = Rc::clone(&on_select);
            div()
                .id(SharedString::from(format!("ocr-engine-{id:?}")))
                .px(px(8.))
                .py(px(4.))
                .rounded(px(CONTROL_RADIUS))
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
                .text_size(px(12.))
                .text_color(if active {
                    theme.accent_strong
                } else if enabled {
                    theme.text_2
                } else {
                    theme.text_3
                })
                .when(enabled, |el| {
                    el.cursor_pointer()
                        .hover(|s| s.bg(theme.surface_hover))
                        .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
                            cx.stop_propagation();
                            on_select(id, window, cx);
                        })
                })
                .child(if enabled {
                    label.to_string()
                } else {
                    format!("{label} · 暂未接入")
                })
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_engine_is_wired() {
        assert!(engine_is_wired(OcrEngineId::Local));
        assert!(!engine_is_wired(OcrEngineId::Manga));
        assert!(!engine_is_wired(OcrEngineId::Openai));
    }

    #[test]
    fn not_available_message_names_the_gap_in_both_languages() {
        assert!(engine_not_available_message(true).contains("暂未接入"));
        assert!(engine_not_available_message(false).contains("not available"));
    }
}
