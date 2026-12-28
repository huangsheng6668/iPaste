//! 截图遮罩的纯状态机：指针事件 → 选区/结果，复用裁剪几何函数，不访问 GPUI 或操作系统。
//!
//! 所有坐标均为「相对本遮罩窗左上角」的逻辑像素，进入 reducer 前先钳制到视口范围内。

use ipaste_platform::capture::{
    is_too_small, to_physical_rect, DisplayFrame, LogicalSelection, PhysicalRect,
};

/// 无冻结帧的预览手势下限。正式截图使用裁剪器的物理像素阈值。
pub const MIN_SELECTION_LOGICAL: f32 = 4.0;

/// 逻辑像素坐标（相对遮罩窗左上角）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LogicalPoint {
    pub x: f32,
    pub y: f32,
}

/// 逻辑像素选区（相对遮罩窗左上角，宽高非负）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayRect {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

/// 与冻结帧共用坐标系，不持有像素或平台窗口。
#[derive(Clone, Copy, Debug)]
pub(crate) struct OverlayGeometry {
    pub origin: (i32, i32),
    pub size: (u32, u32),
    pub scale: f64,
}

impl From<&DisplayFrame> for OverlayGeometry {
    fn from(frame: &DisplayFrame) -> Self {
        Self {
            origin: frame.physical_origin,
            size: frame.physical_size,
            scale: frame.scale_factor,
        }
    }
}

impl OverlayGeometry {
    pub fn matches_viewport(self, (width, height): (f32, f32)) -> bool {
        let matches = |logical: f32, physical: u32| {
            logical.is_finite()
                && logical > 0.
                && (f64::from(logical) * self.scale).round() == f64::from(physical)
        };
        matches(width, self.size.0) && matches(height, self.size.1)
    }

    pub fn physical_rect(self, rect: OverlayRect) -> PhysicalRect {
        to_physical_rect(
            &rect.selection(String::new()),
            self.scale,
            self.size.0,
            self.size.1,
        )
    }
}

impl OverlayRect {
    pub(crate) fn selection(self, display_id: String) -> LogicalSelection {
        LogicalSelection {
            display_id,
            left: self.left.into(),
            top: self.top.into(),
            width: self.width.into(),
            height: self.height.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OverlayEvent {
    PointerDown(LogicalPoint),
    PointerMove(LogicalPoint),
    PointerUp(LogicalPoint),
    Escape,
}

/// 一次事件处理后需要对外产生的结果；`None` 表示不投递。
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub enum OverlayEffect {
    #[default]
    None,
    Confirm(OverlayRect),
    Cancel,
}

/// 手势结束时向 sink 投递的最终结果（每个遮罩窗只投递一次）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OverlayOutcome {
    Confirm(OverlayRect),
    Cancel,
    DisplayChanged,
}

/// 遮罩窗的选区状态（空闲 / 拖拽中 / 已结束，已确认的选区保留用于绘制）。
#[derive(Debug, Default, Clone, PartialEq)]
pub struct OverlaySelection {
    anchor: Option<LogicalPoint>,
    current: Option<LogicalPoint>,
    /// 已确认的选区（Confirm 后保留用于绘制；取消后为空）。
    confirmed: Option<OverlayRect>,
    finished: bool,
}

impl OverlaySelection {
    pub(crate) fn cancel(&mut self) {
        *self = Self {
            finished: true,
            ..Self::default()
        };
    }

    /// 手势是否已结束（Confirm 或 Cancel 已产生，后续事件惰性）。
    pub fn is_finished(&self) -> bool {
        self.finished
    }
}

fn clamp_point(p: LogicalPoint, viewport: (f32, f32)) -> LogicalPoint {
    LogicalPoint {
        x: p.x.clamp(0.0, viewport.0),
        y: p.y.clamp(0.0, viewport.1),
    }
}

/// 规范化（左上角 + 非负宽高）为选区矩形。
fn normalized_rect(a: LogicalPoint, b: LogicalPoint) -> OverlayRect {
    let left = a.x.min(b.x);
    let top = a.y.min(b.y);
    OverlayRect {
        left,
        top,
        width: a.x.max(b.x) - left,
        height: a.y.max(b.y) - top,
    }
}

/// 处理一个遮罩事件，返回需要投递的结果（`None` = 无事发生）。
pub fn reduce_overlay(
    state: &mut OverlaySelection,
    viewport: (f32, f32),
    event: OverlayEvent,
) -> OverlayEffect {
    reduce_for_frame(state, viewport, event, None)
}

pub(crate) fn reduce_for_frame(
    state: &mut OverlaySelection,
    viewport: (f32, f32),
    event: OverlayEvent,
    geometry: Option<OverlayGeometry>,
) -> OverlayEffect {
    if state.finished {
        return OverlayEffect::None;
    }
    // A rotation or DPI transition can resize the image between down and up.
    // Never apply the old coordinates to a newly stretched viewport.
    let invalid = !viewport.0.is_finite()
        || !viewport.1.is_finite()
        || viewport.0 <= 0.
        || viewport.1 <= 0.
        || geometry.is_some_and(|g| !g.matches_viewport(viewport));
    let event = if invalid { OverlayEvent::Escape } else { event };
    match event {
        OverlayEvent::PointerDown(p) => {
            if state.anchor.is_none() {
                let p = clamp_point(p, viewport);
                state.anchor = Some(p);
                state.current = Some(p);
            }
            OverlayEffect::None
        }
        OverlayEvent::PointerMove(p) => {
            if state.anchor.is_some() {
                state.current = Some(clamp_point(p, viewport));
            }
            OverlayEffect::None
        }
        OverlayEvent::PointerUp(p) => {
            let Some(anchor) = state.anchor else {
                return OverlayEffect::None;
            };
            let current = clamp_point(p, viewport);
            state.anchor = None;
            state.current = None;
            state.finished = true;
            let rect = normalized_rect(anchor, current);
            let large_enough = match geometry {
                Some(frame) => !is_too_small(frame.physical_rect(rect)),
                None => rect.width >= MIN_SELECTION_LOGICAL && rect.height >= MIN_SELECTION_LOGICAL,
            };
            if large_enough {
                state.confirmed = Some(rect);
                OverlayEffect::Confirm(rect)
            } else {
                OverlayEffect::Cancel
            }
        }
        OverlayEvent::Escape => {
            state.cancel();
            OverlayEffect::Cancel
        }
    }
}

/// 当前选区：拖拽中为实时矩形，确认后为最终矩形；空闲或已取消时为 `None`。
pub fn overlay_rect(state: &OverlaySelection) -> Option<OverlayRect> {
    if let Some(rect) = state.confirmed {
        return Some(rect);
    }
    let anchor = state.anchor?;
    let current = state.current?;
    Some(normalized_rect(anchor, current))
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEWPORT: (f32, f32) = (800.0, 600.0);

    fn p(x: f32, y: f32) -> LogicalPoint {
        LogicalPoint { x, y }
    }

    fn reduce(state: &mut OverlaySelection, event: OverlayEvent) -> OverlayEffect {
        reduce_overlay(state, VIEWPORT, event)
    }

    #[test]
    fn reverse_drag_normalizes_and_clamps() {
        let mut state = OverlaySelection::default();
        assert_eq!(
            reduce(&mut state, OverlayEvent::PointerDown(p(700.0, 500.0))),
            OverlayEffect::None
        );
        assert_eq!(
            reduce(&mut state, OverlayEvent::PointerMove(p(60.0, 320.0))),
            OverlayEffect::None
        );
        // 拖拽中可见的选区已规范化
        assert_eq!(
            overlay_rect(&state),
            Some(OverlayRect {
                left: 60.0,
                top: 320.0,
                width: 640.0,
                height: 180.0
            })
        );
        // Up(650, 900) 超出视口下边界，y 钳制到 600
        assert_eq!(
            reduce(&mut state, OverlayEvent::PointerUp(p(650.0, 900.0))),
            OverlayEffect::Confirm(OverlayRect {
                left: 650.0,
                top: 500.0,
                width: 50.0,
                height: 100.0
            })
        );
        assert!(state.is_finished());
    }

    #[test]
    fn pointer_up_below_minimum_cancels() {
        let mut state = OverlaySelection::default();
        reduce(&mut state, OverlayEvent::PointerDown(p(10.0, 10.0)));
        assert_eq!(
            reduce(&mut state, OverlayEvent::PointerUp(p(12.0, 11.0))),
            OverlayEffect::Cancel
        );
    }

    #[test]
    fn escape_cancels() {
        let mut state = OverlaySelection::default();
        reduce(&mut state, OverlayEvent::PointerDown(p(10.0, 10.0)));
        assert_eq!(
            reduce(&mut state, OverlayEvent::Escape),
            OverlayEffect::Cancel
        );
        assert_eq!(overlay_rect(&state), None);
    }

    #[test]
    fn events_after_finish_are_inert() {
        let mut state = OverlaySelection::default();
        reduce(&mut state, OverlayEvent::PointerDown(p(10.0, 10.0)));
        assert_eq!(
            reduce(&mut state, OverlayEvent::PointerUp(p(100.0, 100.0))),
            OverlayEffect::Confirm(OverlayRect {
                left: 10.0,
                top: 10.0,
                width: 90.0,
                height: 90.0
            })
        );
        for event in [
            OverlayEvent::PointerDown(p(5.0, 5.0)),
            OverlayEvent::PointerMove(p(200.0, 200.0)),
            OverlayEvent::PointerUp(p(200.0, 200.0)),
            OverlayEvent::Escape,
        ] {
            assert_eq!(reduce(&mut state, event), OverlayEffect::None);
        }
        // 已确认的选区保持不变
        assert_eq!(
            overlay_rect(&state),
            Some(OverlayRect {
                left: 10.0,
                top: 10.0,
                width: 90.0,
                height: 90.0
            })
        );
    }

    #[test]
    fn physical_minimum_is_shared_with_the_cropper_even_above_two_hundred_percent() {
        for (scale, width, valid) in [
            (1., 7., false),
            (1.25, 6.4, true),
            (1.5, 4., false),
            (2.5, 3.2, true),
        ] {
            let mut state = OverlaySelection::default();
            let geometry = OverlayGeometry {
                origin: (-1920, 0),
                size: (1920, 1080),
                scale,
            };
            let viewport = (1920. / scale as f32, 1080. / scale as f32);
            reduce_for_frame(
                &mut state,
                viewport,
                OverlayEvent::PointerDown(p(0., 0.)),
                Some(geometry),
            );
            let result = reduce_for_frame(
                &mut state,
                viewport,
                OverlayEvent::PointerUp(p(width, width)),
                Some(geometry),
            );
            if valid {
                let OverlayEffect::Confirm(rect) = result else {
                    panic!("scale {scale}")
                };
                let pixels = geometry.physical_rect(rect);
                assert_eq!((pixels.width, pixels.height), (8, 8));
            } else {
                assert_eq!(result, OverlayEffect::Cancel);
            }
        }
    }

    #[test]
    fn move_without_drag_does_nothing() {
        let mut state = OverlaySelection::default();
        assert_eq!(
            reduce(&mut state, OverlayEvent::PointerMove(p(100.0, 100.0))),
            OverlayEffect::None
        );
        assert_eq!(overlay_rect(&state), None);
        // 未按下时 Up 同样不产生结果
        assert_eq!(
            reduce(&mut state, OverlayEvent::PointerUp(p(100.0, 100.0))),
            OverlayEffect::None
        );
    }
}
