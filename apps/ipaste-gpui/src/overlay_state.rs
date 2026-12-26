//! 截图遮罩的纯状态机：指针事件 → 选区/结果，不含任何 GPUI 或平台依赖。
//!
//! 所有坐标均为「相对本遮罩窗左上角」的逻辑像素，进入 reducer 前先钳制到视口范围内。

/// 小于该边长的选区视为误触，手势结束时取消而非确认。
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
    if state.finished {
        return OverlayEffect::None;
    }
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
            if rect.width >= MIN_SELECTION_LOGICAL && rect.height >= MIN_SELECTION_LOGICAL {
                state.confirmed = Some(rect);
                OverlayEffect::Confirm(rect)
            } else {
                OverlayEffect::Cancel
            }
        }
        OverlayEvent::Escape => {
            state.anchor = None;
            state.current = None;
            state.finished = true;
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
