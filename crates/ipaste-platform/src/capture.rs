//! 多显示器冻结帧截图端口、显示器与冻结帧匹配、物理像素选区几何换算与有界帧内存协调器。

use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

pub const MIN_SELECTION_PHYSICAL: u32 = 8;
pub const DEFAULT_MAX_SESSION_FRAME_BYTES: usize = 128 * 1024 * 1024;
/// 逻辑原点换算出的物理原点与冻结帧物理原点的最大允许偏差（两轴都必须命中）。
const FRAME_MATCH_TOLERANCE_PX: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhysicalRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogicalSelection {
    pub display_id: String,
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DisplayFrame {
    pub display_id: String,
    pub physical_origin: (i32, i32),
    pub physical_size: (u32, u32),
    pub scale_factor: f64,
    /// 不可变 RGBA8 冻结帧像素（按 `width * height * 4` 排列）。
    pub immutable_pixels: Arc<Vec<u8>>,
}

impl DisplayFrame {
    pub fn expected_byte_len(&self) -> Option<usize> {
        let pixels = (self.physical_size.0 as usize).checked_mul(self.physical_size.1 as usize)?;
        pixels.checked_mul(4)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureError {
    PermissionDenied,
    NoDisplays,
    FrameMemoryExceeded { actual: usize, limit: usize },
    DisplayTopologyChanged(String),
    SelectionTooSmall,
    Cancelled,
    ConcurrentSessionActive,
    SessionNotFound(u64),
    InvalidFrameBuffer,
    CaptureFailed(String),
    UnsupportedPlatform,
}

impl fmt::Display for CaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PermissionDenied => write!(f, "缺少屏幕录制权限"),
            Self::NoDisplays => write!(f, "未检测到可用显示器"),
            Self::FrameMemoryExceeded { actual, limit } => {
                write!(f, "冻结帧内存超限（{actual} > {limit} 字节）")
            }
            Self::DisplayTopologyChanged(id) => write!(f, "显示器拓扑已变化：{id}"),
            Self::SelectionTooSmall => write!(f, "选区过小"),
            Self::Cancelled => write!(f, "截图已取消"),
            Self::ConcurrentSessionActive => write!(f, "已有进行中的截图会话"),
            Self::SessionNotFound(id) => write!(f, "截图会话不存在：{id}"),
            Self::InvalidFrameBuffer => write!(f, "冻结帧像素缓冲尺寸非法"),
            Self::CaptureFailed(reason) => write!(f, "抓屏失败：{reason}"),
            Self::UnsupportedPlatform => write!(f, "当前平台不支持屏幕截图"),
        }
    }
}

impl std::error::Error for CaptureError {}

/// 平台抓屏端口：必须在展示任何遮罩窗口前冻结所有显示器像素。
pub trait ScreenshotCapturePort: Send + Sync {
    fn freeze_displays(&self) -> Result<Vec<DisplayFrame>, CaptureError>;
}

/// 按 GPUI 显示器的逻辑原点与缩放，在冻结帧列表中定位对应帧的下标。
///
/// UI 层只知道显示器的逻辑原点，而冻结帧记录的是物理原点，因此用
/// `round(logical_origin * scale_factor)` 换算后再比较，两轴差值均不超过
/// 2 物理像素才算命中；没有任何帧命中时返回 `None`（拓扑已变化）。
pub fn match_frame(
    frames: &[DisplayFrame],
    logical_origin: (f32, f32),
    scale_factor: f32,
) -> Option<usize> {
    if !scale_factor.is_finite()
        || scale_factor <= 0.1
        || !logical_origin.0.is_finite()
        || !logical_origin.1.is_finite()
    {
        return None;
    }
    let target_x = (logical_origin.0 * scale_factor).round() as i32;
    let target_y = (logical_origin.1 * scale_factor).round() as i32;
    frames.iter().position(|frame| {
        frame.physical_origin.0.abs_diff(target_x) <= FRAME_MATCH_TOLERANCE_PX
            && frame.physical_origin.1.abs_diff(target_y) <= FRAME_MATCH_TOLERANCE_PX
    })
}

/// 方向无关归一化：任意拖拽方向转为正宽高的左上角坐标。
pub fn normalize_selection(left: f64, top: f64, width: f64, height: f64) -> (f64, f64, f64, f64) {
    let x = if width < 0.0 { left + width } else { left };
    let y = if height < 0.0 { top + height } else { top };
    (x, y, width.abs(), height.abs())
}

/// 逻辑像素选区 × 显示器缩放 → 显示器内物理像素矩形，clamp 到显示器边界。
/// 分别向外取整左右边界。起点带有小数时，只对尺寸向上取整仍可能漏掉最后一列像素。
pub fn to_physical_rect(
    selection: &LogicalSelection,
    scale_factor: f64,
    monitor_width: u32,
    monitor_height: u32,
) -> PhysicalRect {
    let scale = if scale_factor.is_finite() && scale_factor > 0.1 {
        scale_factor
    } else {
        1.0
    };
    let (x, y, w, h) = normalize_selection(
        selection.left,
        selection.top,
        selection.width,
        selection.height,
    );
    let axis = |start: f64, length: f64, limit: u32| {
        if !start.is_finite() || !length.is_finite() || length <= 0.0 {
            return (0, 0);
        }
        // GPUI stores both endpoints and their difference as f32. Multiplying
        // back by 125% can turn pixel 13 into 12.9999995. Snap only within
        // the rounding error of that round trip, before rounding outwards.
        let edge = |logical: f64| {
            let value = logical * scale;
            let nearest = value.round();
            if (value - nearest).abs() <= f64::from(f32::EPSILON) * value.abs() {
                nearest
            } else {
                value
            }
        };
        let first = (edge(start).floor() as u32).min(limit);
        let end = (edge(start + length).ceil() as u32).min(limit);
        (first, end.saturating_sub(first))
    };
    let (x, width) = axis(x, w, monitor_width);
    let (y, height) = axis(y, h, monitor_height);
    PhysicalRect {
        x,
        y,
        width,
        height,
    }
}

pub fn is_too_small(rect: PhysicalRect) -> bool {
    rect.width < MIN_SELECTION_PHYSICAL || rect.height < MIN_SELECTION_PHYSICAL
}

#[derive(Debug, Clone)]
pub struct ScreenshotSession {
    pub id: u64,
    pub generation: u64,
    pub frames: Vec<DisplayFrame>,
    pub total_bytes: usize,
}

/// 截图会话协调器：负责先冻结后遮罩、并发互斥、帧内存上限与确定性释放。
pub struct ScreenshotCoordinator {
    port: Arc<dyn ScreenshotCapturePort>,
    max_total_bytes: usize,
    next_id: u64,
    active: Option<ScreenshotSession>,
}

impl ScreenshotCoordinator {
    pub fn new(port: Arc<dyn ScreenshotCapturePort>, max_total_bytes: usize) -> Self {
        Self {
            port,
            max_total_bytes,
            next_id: 0,
            active: None,
        }
    }

    pub fn begin_session(&mut self) -> Result<u64, CaptureError> {
        if self.active.is_some() {
            return Err(CaptureError::ConcurrentSessionActive);
        }
        let frames = self.port.freeze_displays()?;
        if frames.is_empty() {
            return Err(CaptureError::NoDisplays);
        }
        let mut total_bytes = 0usize;
        let mut display_ids = std::collections::HashSet::new();
        for frame in &frames {
            // crop_selection locates the source by id. Never let a second
            // display silently select pixels from the first one.
            if frame.display_id.is_empty() || !display_ids.insert(&frame.display_id) {
                return Err(CaptureError::DisplayTopologyChanged(
                    frame.display_id.clone(),
                ));
            }
            if frame.physical_size.0 == 0
                || frame.physical_size.1 == 0
                || !frame.scale_factor.is_finite()
                || frame.scale_factor <= 0.1
            {
                return Err(CaptureError::InvalidFrameBuffer);
            }
            let expected = frame
                .expected_byte_len()
                .ok_or(CaptureError::InvalidFrameBuffer)?;
            if frame.immutable_pixels.len() != expected {
                return Err(CaptureError::InvalidFrameBuffer);
            }
            total_bytes = total_bytes
                .checked_add(frame.immutable_pixels.len())
                .ok_or(CaptureError::FrameMemoryExceeded {
                    actual: usize::MAX,
                    limit: self.max_total_bytes,
                })?;
            if total_bytes > self.max_total_bytes {
                return Err(CaptureError::FrameMemoryExceeded {
                    actual: total_bytes,
                    limit: self.max_total_bytes,
                });
            }
        }

        self.next_id += 1;
        let id = self.next_id;
        self.active = Some(ScreenshotSession {
            id,
            generation: id,
            frames,
            total_bytes,
        });
        Ok(id)
    }

    pub fn session(&self, session_id: u64) -> Option<&ScreenshotSession> {
        self.active.as_ref().filter(|s| s.id == session_id)
    }

    /// 从冻结帧裁剪 RGBA8 选区像素：绝不读取遮罩层或实时屏幕像素。
    pub fn crop_selection(
        &self,
        session_id: u64,
        selection: &LogicalSelection,
    ) -> Result<(PhysicalRect, Vec<u8>), CaptureError> {
        let session = self
            .session(session_id)
            .ok_or(CaptureError::SessionNotFound(session_id))?;
        let frame = session
            .frames
            .iter()
            .find(|f| f.display_id == selection.display_id)
            .ok_or_else(|| CaptureError::DisplayTopologyChanged(selection.display_id.clone()))?;

        let rect = to_physical_rect(
            selection,
            frame.scale_factor,
            frame.physical_size.0,
            frame.physical_size.1,
        );
        if is_too_small(rect) {
            return Err(CaptureError::SelectionTooSmall);
        }

        let stride = (frame.physical_size.0 as usize) * 4;
        let row_bytes = (rect.width as usize) * 4;
        let mut cropped = Vec::with_capacity(row_bytes * (rect.height as usize));
        for row in rect.y..(rect.y + rect.height) {
            let start = (row as usize) * stride + (rect.x as usize) * 4;
            cropped.extend_from_slice(&frame.immutable_pixels[start..start + row_bytes]);
        }
        Ok((rect, cropped))
    }

    pub fn release_session(&mut self, session_id: u64) -> bool {
        if self.active.as_ref().is_some_and(|s| s.id == session_id) {
            self.active = None;
            true
        } else {
            false
        }
    }

    pub fn active_frame_count(&self) -> usize {
        self.active.as_ref().map_or(0, |s| s.frames.len())
    }

    pub fn active_frame_bytes(&self) -> usize {
        self.active.as_ref().map_or(0, |s| s.total_bytes)
    }
}
