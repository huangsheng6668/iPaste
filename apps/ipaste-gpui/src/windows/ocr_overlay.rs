//! 截图全屏选区遮罩窗口（每个显示器一扇：显示冻结帧、拖拽选区，结束时向 sink 投递一次结果）。
//!
//! 坐标均为相对本窗口左上角的逻辑像素；手势结束（确认或取消）后所有事件惰性。

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    div, prelude::*, Context, FocusHandle, Focusable, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Render, RenderImage, Window,
};

use crate::overlay_state::{
    overlay_rect, reduce_overlay, LogicalPoint, OverlayEffect, OverlayEvent, OverlayOutcome,
    OverlayRect, OverlaySelection,
};
use crate::theme::ThemeMode;

/// 把窗口内逻辑像素坐标转为选区坐标（未钳制，由 reducer 钳制）。
fn logical_point(position: gpui::Point<gpui::Pixels>) -> LogicalPoint {
    LogicalPoint {
        x: f32::from(position.x),
        y: f32::from(position.y),
    }
}
use crate::views::ocr::selection_layer::render_selection_layer;

/// 接收遮罩结果的回调（每个遮罩窗的手势恰好调用一次）。
pub type OverlayOutcomeSink = Rc<dyn Fn(OverlayOutcome)>;

pub struct OcrOverlayWindow {
    /// 所属显示器（由 `open_overlay_window` 打开后回填）。
    pub display_id: Option<gpui::DisplayId>,
    frame: Option<Arc<RenderImage>>,
    sink: Option<OverlayOutcomeSink>,
    selection: OverlaySelection,
    reported: bool,
    theme_mode: ThemeMode,
    focus_handle: FocusHandle,
}

impl OcrOverlayWindow {
    pub fn new(
        frame: Option<Arc<RenderImage>>,
        sink: Option<OverlayOutcomeSink>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        // 按键只送达已聚焦的窗口：创建时聚焦根视图，Esc 才能到达遮罩。
        window.focus(&focus_handle);
        Self {
            display_id: None,
            frame,
            sink,
            selection: OverlaySelection::default(),
            reported: false,
            theme_mode: ThemeMode::System,
            focus_handle,
        }
    }

    /// 当前选区（拖拽中为实时矩形；空闲或已取消时为 `None`）。
    pub fn rect(&self) -> Option<OverlayRect> {
        overlay_rect(&self.selection)
    }

    /// 手势是否已结束（结果已投递）。
    pub fn is_finished(&self) -> bool {
        self.selection.is_finished()
    }

    /// 把一个遮罩事件交给 reducer；若产生结果，则恰好一次投递给 sink。
    fn dispatch(&mut self, event: OverlayEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.reported {
            return;
        }
        let viewport = (
            f32::from(window.viewport_size().width),
            f32::from(window.viewport_size().height),
        );
        match reduce_overlay(&mut self.selection, viewport, event) {
            OverlayEffect::None => cx.notify(),
            OverlayEffect::Confirm(rect) => {
                self.reported = true;
                cx.notify();
                if let Some(sink) = self.sink.clone() {
                    sink(OverlayOutcome::Confirm(rect));
                }
            }
            OverlayEffect::Cancel => {
                self.reported = true;
                cx.notify();
                if let Some(sink) = self.sink.clone() {
                    sink(OverlayOutcome::Cancel);
                }
            }
        }
    }
}

impl Focusable for OcrOverlayWindow {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for OcrOverlayWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let system_dark = matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        let theme = self.theme_mode.resolve(system_dark);
        let viewport = (
            f32::from(window.viewport_size().width),
            f32::from(window.viewport_size().height),
        );

        div()
            .id("ocr-overlay-root")
            .size_full()
            .track_focus(&self.focus_handle)
            // Esc 取消（按键只送达已聚焦元素，冒泡阶段处理）。
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    view.dispatch(OverlayEvent::Escape, window, cx);
                }
            }))
            .cursor_crosshair()
            .debug_selector(|| "ocr-overlay-root".into())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, event: &MouseDownEvent, window, cx| {
                    let point = logical_point(event.position);
                    view.dispatch(OverlayEvent::PointerDown(point), window, cx);
                }),
            )
            .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, window, cx| {
                let point = logical_point(event.position);
                view.dispatch(OverlayEvent::PointerMove(point), window, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|view, event: &MouseUpEvent, window, cx| {
                    let point = logical_point(event.position);
                    view.dispatch(OverlayEvent::PointerUp(point), window, cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|view, event: &MouseUpEvent, window, cx| {
                    let point = logical_point(event.position);
                    view.dispatch(OverlayEvent::PointerUp(point), window, cx);
                }),
            )
            .child(render_selection_layer(
                self.frame.clone(),
                self.rect(),
                viewport,
                theme,
            ))
    }
}
