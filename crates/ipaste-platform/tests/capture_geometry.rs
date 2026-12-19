//! Phase 3 Task 4 & Task 7：多屏冻结帧选区几何、先冻结后遮罩不变式、100 次取消循环资源归零与权限降级测试。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use ipaste_platform::capture::{
    is_too_small, normalize_selection, to_physical_rect, CaptureError, DisplayFrame,
    LogicalSelection, PhysicalRect, ScreenshotCapturePort, ScreenshotCoordinator,
    DEFAULT_MAX_SESSION_FRAME_BYTES,
};
use ipaste_platform::permissions::{PermissionPort, PermissionStatus, StaticPermissionPort};

fn solid_rgba(width: u32, height: u32, rgba: [u8; 4]) -> Arc<Vec<u8>> {
    let mut buf = Vec::with_capacity((width as usize) * (height as usize) * 4);
    for _ in 0..(width as usize * height as usize) {
        buf.extend_from_slice(&rgba);
    }
    Arc::new(buf)
}

struct MarkerCapturePort {
    overlay_visible: Arc<AtomicBool>,
    frames: Vec<DisplayFrame>,
}

impl ScreenshotCapturePort for MarkerCapturePort {
    fn freeze_displays(&self) -> Result<Vec<DisplayFrame>, CaptureError> {
        // 如果在遮罩显示后才抓屏，返回黑色遮罩像素以暴露顺序 bug
        if self.overlay_visible.load(Ordering::SeqCst) {
            let mut tainted = self.frames.clone();
            for f in &mut tainted {
                f.immutable_pixels =
                    solid_rgba(f.physical_size.0, f.physical_size.1, [0, 0, 0, 255]);
            }
            return Ok(tainted);
        }
        Ok(self.frames.clone())
    }
}

#[test]
fn negative_display_origins_are_preserved() {
    let left_monitor = DisplayFrame {
        display_id: "left".to_string(),
        physical_origin: (-1920, -240),
        physical_size: (1920, 1080),
        scale_factor: 1.0,
        immutable_pixels: solid_rgba(1920, 1080, [10, 20, 30, 255]),
    };
    let port = Arc::new(MarkerCapturePort {
        overlay_visible: Arc::new(AtomicBool::new(false)),
        frames: vec![left_monitor],
    });
    let mut coord = ScreenshotCoordinator::new(port, DEFAULT_MAX_SESSION_FRAME_BYTES);
    let sid = coord.begin_session().unwrap();
    let session = coord.session(sid).unwrap();
    assert_eq!(session.frames[0].physical_origin, (-1920, -240));
    coord.release_session(sid);
}

#[test]
fn mixed_scale_selection_maps_to_physical_pixels() {
    let sel = LogicalSelection {
        display_id: "retina".to_string(),
        left: 10.4,
        top: 10.6,
        width: 50.1,
        height: 25.1,
    };
    let retina = to_physical_rect(&sel, 2.0, 2880, 1800);
    assert_eq!(
        retina,
        PhysicalRect {
            x: 20,
            y: 21,
            width: 101,
            height: 51,
        }
    );
    let scaled_150 = to_physical_rect(
        &LogicalSelection {
            display_id: "win150".to_string(),
            left: 0.0,
            top: 0.0,
            width: 100.0,
            height: 50.0,
        },
        1.5,
        200,
        200,
    );
    assert_eq!(
        scaled_150,
        PhysicalRect {
            x: 0,
            y: 0,
            width: 150,
            height: 75,
        }
    );
}

#[test]
fn reverse_drag_normalizes_bounds() {
    assert_eq!(
        normalize_selection(40.0, 60.0, -30.0, -40.0),
        (10.0, 20.0, 30.0, 40.0)
    );
    assert_eq!(
        normalize_selection(40.0, 20.0, -30.0, 40.0),
        (10.0, 20.0, 30.0, 40.0)
    );
}

#[test]
fn selection_is_clamped_per_display() {
    let clamped = to_physical_rect(
        &LogicalSelection {
            display_id: "d0".to_string(),
            left: 90.0,
            top: 90.0,
            width: 100.0,
            height: 100.0,
        },
        1.0,
        100,
        100,
    );
    assert_eq!(
        clamped,
        PhysicalRect {
            x: 90,
            y: 90,
            width: 10,
            height: 10,
        }
    );
    assert!(is_too_small(PhysicalRect {
        x: 0,
        y: 0,
        width: 7,
        height: 100,
    }));
    assert!(!is_too_small(clamped));
}

#[test]
fn freeze_before_overlay_crop_returns_marker_and_never_overlay() {
    let overlay_visible = Arc::new(AtomicBool::new(false));
    let marker_rgba = [42, 168, 155, 255];
    let frame = DisplayFrame {
        display_id: "primary".to_string(),
        physical_origin: (0, 0),
        physical_size: (64, 64),
        scale_factor: 1.0,
        immutable_pixels: solid_rgba(64, 64, marker_rgba),
    };
    let port = Arc::new(MarkerCapturePort {
        overlay_visible: Arc::clone(&overlay_visible),
        frames: vec![frame],
    });
    let mut coord = ScreenshotCoordinator::new(port, DEFAULT_MAX_SESSION_FRAME_BYTES);

    // 1) 先冻结显示器
    let sid = coord.begin_session().unwrap();
    // 2) 再展示遮罩窗口
    overlay_visible.store(true, Ordering::SeqCst);
    // 3) 裁剪必须命中冻结帧标记像素，绝不包含遮罩像素
    let (rect, pixels) = coord
        .crop_selection(
            sid,
            &LogicalSelection {
                display_id: "primary".to_string(),
                left: 8.0,
                top: 8.0,
                width: 16.0,
                height: 16.0,
            },
        )
        .unwrap();
    assert_eq!(rect.width, 16);
    assert_eq!(rect.height, 16);
    assert_eq!(&pixels[0..4], &marker_rgba);
    coord.release_session(sid);
}

#[test]
fn concurrent_session_and_hot_unplug_and_100_cancel_cycles_release_memory() {
    let frame = DisplayFrame {
        display_id: "d1".to_string(),
        physical_origin: (0, 0),
        physical_size: (32, 32),
        scale_factor: 1.0,
        immutable_pixels: solid_rgba(32, 32, [1, 2, 3, 255]),
    };
    let port = Arc::new(MarkerCapturePort {
        overlay_visible: Arc::new(AtomicBool::new(false)),
        frames: vec![frame],
    });
    let mut coord = ScreenshotCoordinator::new(port, DEFAULT_MAX_SESSION_FRAME_BYTES);

    let sid = coord.begin_session().unwrap();
    // 并发启动必须被拒绝
    assert_eq!(
        coord.begin_session(),
        Err(CaptureError::ConcurrentSessionActive)
    );
    // 不存在的显示器（热拔出/拓扑变化）返回显式错误
    let unplug_err = coord
        .crop_selection(
            sid,
            &LogicalSelection {
                display_id: "unplugged-monitor".to_string(),
                left: 0.0,
                top: 0.0,
                width: 16.0,
                height: 16.0,
            },
        )
        .unwrap_err();
    assert!(matches!(
        unplug_err,
        CaptureError::DisplayTopologyChanged(_)
    ));
    assert!(coord.release_session(sid));

    // 100 次开启/取消循环后活跃帧数与字节数归零
    for _ in 0..100 {
        let s = coord.begin_session().unwrap();
        assert_eq!(coord.active_frame_count(), 1);
        assert!(coord.active_frame_bytes() > 0);
        assert!(coord.release_session(s));
    }
    assert_eq!(coord.active_frame_count(), 0);
    assert_eq!(coord.active_frame_bytes(), 0);
}

#[test]
fn permission_denial_keeps_clipboard_history_usable() {
    let denied_all = StaticPermissionPort {
        accessibility: PermissionStatus::Denied,
        screen_recording: PermissionStatus::Denied,
    };
    let snap = denied_all.snapshot();
    assert!(snap.clipboard_history_usable());
    assert!(!snap.can_direct_paste());
    assert!(!snap.can_screenshot_ocr());

    let screen_only = StaticPermissionPort {
        accessibility: PermissionStatus::Denied,
        screen_recording: PermissionStatus::Granted,
    };
    let snap2 = screen_only.snapshot();
    assert!(snap2.clipboard_history_usable());
    assert!(!snap2.can_direct_paste());
    assert!(snap2.can_screenshot_ocr());
}
