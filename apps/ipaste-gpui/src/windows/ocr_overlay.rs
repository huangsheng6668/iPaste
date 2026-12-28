//! 截图全屏选区遮罩窗口（每个显示器一扇：显示冻结帧、拖拽选区，结束时向 sink 投递一次结果）。
//!
//! 坐标均为相对本窗口左上角的逻辑像素；手势结束（确认或取消）后所有事件惰性。

#[cfg(windows)]
mod placement;

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    div, prelude::*, Context, FocusHandle, Focusable, IntoElement, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Render, RenderImage, Window,
};

use crate::overlay_state::{
    overlay_rect, reduce_for_frame, LogicalPoint, OverlayEffect, OverlayEvent, OverlayGeometry,
    OverlayOutcome, OverlayRect, OverlaySelection,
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
    pub(crate) geometry: Option<OverlayGeometry>,
    #[cfg(windows)]
    native_placed: bool,
    frame: Option<Arc<RenderImage>>,
    sink: Option<OverlayOutcomeSink>,
    selection: OverlaySelection,
    reported: bool,
    was_active: bool,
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
        cx.on_release(|view, cx| {
            if let Some(frame) = view.frame.take() {
                cx.drop_image(frame, None);
            }
        })
        .detach();
        cx.observe_window_bounds(window, |view, window, cx| {
            if view.frame.is_some() && !view.layout_matches(window) {
                view.report_layout_change(cx);
            }
        })
        .detach();
        let view = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            if let Some(view) = view.upgrade() {
                view.update(cx, |view, cx| {
                    view.dispatch(OverlayEvent::Escape, window, cx)
                });
            }
            true
        });
        Self {
            display_id: None,
            geometry: None,
            #[cfg(windows)]
            native_placed: false,
            frame,
            sink,
            selection: OverlaySelection::default(),
            reported: false,
            was_active: window.is_window_active(),
            theme_mode: ThemeMode::System,
            focus_handle,
        }
    }

    /// Losing mouse capture can leave a late button-up on the old monitor.
    /// Discard only that gesture, keeping the other overlays usable.
    pub(crate) fn activation_changed(&mut self, active: bool, cx: &mut Context<Self>) {
        self.was_active |= active;
        if !active && !self.reported && self.rect().is_some() {
            self.selection = OverlaySelection::default();
            cx.notify();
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

    fn layout_matches(&self, window: &Window) -> bool {
        #[cfg(windows)]
        if !self.still_aligned(window) {
            return false;
        }
        let size = window.viewport_size();
        self.geometry
            .is_none_or(|frame| frame.matches_viewport((size.width.into(), size.height.into())))
    }

    fn report_layout_change(&mut self, cx: &mut Context<Self>) {
        if self.reported {
            return;
        }
        self.reported = true;
        self.selection.cancel();
        cx.notify();
        if let Some(sink) = self.sink.take() {
            sink(OverlayOutcome::DisplayChanged);
        }
    }

    /// 把一个遮罩事件交给 reducer；若产生结果，则恰好一次投递给 sink。
    fn dispatch(&mut self, event: OverlayEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.reported {
            return;
        }
        if event != OverlayEvent::Escape
            && ((self.geometry.is_some() && self.frame.is_none())
                || (self.was_active && !window.is_window_active()))
        {
            return;
        }
        if matches!(
            event,
            OverlayEvent::PointerDown(_) | OverlayEvent::PointerUp(_)
        ) && !self.layout_matches(window)
        {
            self.report_layout_change(cx);
            return;
        }
        let viewport = (
            f32::from(window.viewport_size().width),
            f32::from(window.viewport_size().height),
        );
        if matches!(
            event,
            OverlayEvent::PointerMove(_) | OverlayEvent::PointerUp(_)
        ) && self.rect().is_none()
        {
            return;
        }
        match reduce_for_frame(&mut self.selection, viewport, event, self.geometry) {
            OverlayEffect::None => cx.notify(),
            OverlayEffect::Confirm(rect) => {
                self.reported = true;
                cx.notify();
                if let Some(sink) = self.sink.take() {
                    sink(OverlayOutcome::Confirm(rect));
                }
            }
            OverlayEffect::Cancel => {
                self.reported = true;
                cx.notify();
                if let Some(sink) = self.sink.take() {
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
                if event.keystroke.key == "escape"
                    && (!view.was_active || window.is_window_active())
                {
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
                self.rect().map(|rect| {
                    let size = self
                        .geometry
                        .map(|g| g.physical_rect(rect))
                        .map(|p| (p.width, p.height))
                        .unwrap_or((rect.width.round() as u32, rect.height.round() as u32));
                    (rect, size)
                }),
                viewport,
                theme,
            ))
    }
}
