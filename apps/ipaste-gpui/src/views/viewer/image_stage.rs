//! 查看器图片舞台（真实位图渲染、等比适应/缩放、拖拽平移、滚轮缩放、双击 100%↔200% 切换与旋转展示）。

use std::sync::Arc;

use gpui::{
    canvas, div, img, prelude::*, px, App, FontWeight, IntoElement, MouseButton, ObjectFit,
    RenderImage, ScrollDelta, ScrollWheelEvent, Window,
};

use crate::assets::icon;
use crate::image_util::{clamp_pan_offset, compute_stage_image_size};
use crate::theme::{mono_font_family, ThemeTokens, CARD_RADIUS};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ImageStageAction {
    ZoomIn,
    ZoomOut,
    ToggleZoom,
    DragStart { x: f32, y: f32 },
    DragMove { x: f32, y: f32 },
    DragEnd,
    StageResized { width: f32, height: f32 },
}

pub struct ImageStageModel<'a> {
    pub image_path: &'a str,
    pub render_image: Option<&'a Arc<RenderImage>>,
    pub image_size: Option<(u32, u32)>,
    pub loading: bool,
    pub error: Option<&'a str>,
    pub stage_size_px: (f32, f32),
    pub pan_offset: (f32, f32),
    pub zoom_percent: u16,
    pub rotation_degrees: u16,
    pub zh: bool,
}

pub fn render_image_stage(
    model: ImageStageModel<'_>,
    theme: ThemeTokens,
    on_action: impl Fn(ImageStageAction, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let (stage_w, stage_h) = model.stage_size_px;
    let on_measure = on_action.clone();
    let on_wheel = on_action.clone();
    let on_mouse_down = on_action.clone();
    let on_mouse_move = on_action.clone();
    let on_mouse_up = on_action;

    let stage_content =
        if let (Some(render_img), Some((iw, ih))) = (model.render_image, model.image_size) {
            let (draw_w, draw_h) =
                compute_stage_image_size(iw, ih, stage_w, stage_h, model.zoom_percent);
            let (pan_x, pan_y) = clamp_pan_offset(
                model.pan_offset.0,
                model.pan_offset.1,
                draw_w,
                draw_h,
                stage_w,
                stage_h,
            );
            let left = (stage_w - draw_w) * 0.5 + pan_x;
            let top = (stage_h - draw_h) * 0.5 + pan_y;
            let hint = if model.zh {
                "滚轮缩放 · 双击切换 200% · 放大后拖动"
            } else {
                "Wheel zoom · Double-click 200% · Drag when zoomed"
            };
            div()
                .relative()
                .size_full()
                .overflow_hidden()
                .child(
                    img(Arc::clone(render_img))
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(draw_w))
                        .h(px(draw_h))
                        .object_fit(ObjectFit::Fill),
                )
                .child(
                    div()
                        .absolute()
                        .bottom(px(10.))
                        .left(px(12.))
                        .px(px(10.))
                        .py(px(3.))
                        .rounded_full()
                        .border_1()
                        .border_color(theme.border_hairline)
                        .bg(theme.surface)
                        .font_family(mono_font_family())
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_2)
                        .child(format!(
                            "{iw} × {ih} · {}% · {}° · {hint}",
                            model.zoom_percent, model.rotation_degrees
                        )),
                )
                .into_any_element()
        } else if model.loading {
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .child(icon("image", 24.0, theme.accent_strong))
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_2)
                        .child(if model.zh {
                            "正在加载图片…"
                        } else {
                            "Loading image…"
                        }),
                )
                .into_any_element()
        } else {
            let err_text = model.error.unwrap_or(if model.zh {
                "图片文件不存在或无法解码"
            } else {
                "Image file missing or unreadable"
            });
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .p(px(16.))
                .child(
                    div()
                        .size(px(48.))
                        .rounded(px(CARD_RADIUS))
                        .bg(theme.surface)
                        .border_1()
                        .border_color(theme.border_hairline)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon("image", 22.0, theme.text_3)),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_1)
                        .child(err_text.to_string()),
                )
                .when(!model.image_path.is_empty(), |el| {
                    el.child(
                        div()
                            .max_w(px(520.))
                            .truncate()
                            .font_family(mono_font_family())
                            .text_size(px(11.))
                            .text_color(theme.text_3)
                            .child(model.image_path.to_string()),
                    )
                })
                .into_any_element()
        };

    div()
        .flex_1()
        .w_full()
        .min_h(px(0.))
        .p(px(14.))
        .bg(theme.bg_app)
        .flex()
        .flex_col()
        .overflow_hidden()
        .child(
            div()
                .relative()
                .flex_1()
                .w_full()
                .min_h(px(0.))
                .rounded(px(CARD_RADIUS))
                .border_1()
                .border_color(theme.border_hairline)
                .bg(theme.surface_code)
                .overflow_hidden()
                .when(
                    model.zoom_percent > 100 && model.render_image.is_some(),
                    |el| el.cursor_grab(),
                )
                .on_scroll_wheel(move |ev: &ScrollWheelEvent, window, cx| {
                    let y = match ev.delta {
                        ScrollDelta::Lines(pt) => pt.y,
                        ScrollDelta::Pixels(pt) => f32::from(pt.y),
                    };
                    if y.abs() > 0.01 {
                        cx.stop_propagation();
                        if y > 0.0 {
                            on_wheel(ImageStageAction::ZoomIn, window, cx);
                        } else {
                            on_wheel(ImageStageAction::ZoomOut, window, cx);
                        }
                    }
                })
                .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                    cx.stop_propagation();
                    if ev.click_count >= 2 {
                        on_mouse_down(ImageStageAction::ToggleZoom, window, cx);
                    } else {
                        on_mouse_down(
                            ImageStageAction::DragStart {
                                x: f32::from(ev.position.x),
                                y: f32::from(ev.position.y),
                            },
                            window,
                            cx,
                        );
                    }
                })
                .on_mouse_move(move |ev, window, cx| {
                    if ev.pressed_button == Some(MouseButton::Left) {
                        on_mouse_move(
                            ImageStageAction::DragMove {
                                x: f32::from(ev.position.x),
                                y: f32::from(ev.position.y),
                            },
                            window,
                            cx,
                        );
                    } else {
                        on_mouse_move(ImageStageAction::DragEnd, window, cx);
                    }
                })
                .on_mouse_up(MouseButton::Left, move |_ev, window, cx| {
                    on_mouse_up(ImageStageAction::DragEnd, window, cx);
                })
                // 测量真实舞台宽高（置于内容之前避免遮挡交互，通过 defer 避免 paint 内 notify）
                .child(
                    canvas(
                        |bounds, _window, _cx| {
                            (f32::from(bounds.size.width), f32::from(bounds.size.height))
                        },
                        move |_bounds, (w, h), window, cx| {
                            if w >= 32.0
                                && h >= 32.0
                                && ((w - stage_w).abs() >= 2.0 || (h - stage_h).abs() >= 2.0)
                            {
                                let cb = on_measure.clone();
                                window.defer(cx, move |window, cx| {
                                    cb(
                                        ImageStageAction::StageResized {
                                            width: w,
                                            height: h,
                                        },
                                        window,
                                        cx,
                                    );
                                });
                            }
                        },
                    )
                    .absolute()
                    .inset_0()
                    .size_full(),
                )
                .child(stage_content),
        )
}
