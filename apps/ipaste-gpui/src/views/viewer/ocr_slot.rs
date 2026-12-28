//! 图片查看器的整图识别入口。只有用户选择云端时才允许发送图片。
use gpui::{div, prelude::*, px, App, IntoElement, MouseButton, Window};
use ipaste_core::model::OcrEngine;

use crate::theme::{ThemeTokens, CONTROL_RADIUS};

pub fn render_ocr_slot(
    ready: bool,
    preparing: bool,
    zh: bool,
    theme: ThemeTokens,
    on_recognize: impl Fn(OcrEngine, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let local = match (cfg!(windows), zh) {
        (true, true) => "本地识别 · O",
        (true, false) => "Local OCR · O",
        (false, true) => "本地识别不可用",
        (false, false) => "Local OCR unavailable",
    };
    let cloud = if zh { "云端识别" } else { "Cloud OCR" };
    let label = match (preparing, zh) {
        (true, true) => "正在准备图片…",
        (true, false) => "Preparing…",
        (false, true) => "识别整张图片",
        (false, false) => "Full image",
    };
    div()
        .w_full()
        .flex_shrink_0()
        .px(px(12.))
        .py(px(8.))
        .border_t_1()
        .border_color(theme.border_hairline)
        .bg(theme.surface_inset)
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .min_w_0()
                .flex_1()
                .truncate()
                .text_size(px(12.))
                .text_color(theme.text_2)
                .child(label),
        )
        .children(
            [
                (OcrEngine::Local, local, "viewer-ocr-local"),
                (OcrEngine::Openai, cloud, "viewer-ocr-cloud"),
            ]
            .into_iter()
            .map(|(engine, text, id)| {
                let ready = ready && (engine != OcrEngine::Local || cfg!(windows));
                let on_recognize = on_recognize.clone();
                div()
                    .h(px(28.))
                    .px(px(10.))
                    .rounded(px(CONTROL_RADIUS))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .text_size(px(12.))
                    .bg(if engine == OcrEngine::Local {
                        theme.accent_soft
                    } else {
                        theme.surface
                    })
                    .text_color(if ready {
                        theme.accent_strong
                    } else {
                        theme.text_faint
                    })
                    .when(ready, |el| {
                        el.debug_selector(move || id.into())
                            .cursor_pointer()
                            .hover(|s| s.bg(theme.surface_hover))
                            .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                                cx.stop_propagation();
                                on_recognize(engine, w, cx);
                            })
                    })
                    .child(text)
            }),
        )
}
