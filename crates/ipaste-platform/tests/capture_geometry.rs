//! Phase 3 Task 4 & Task 7：多屏冻结帧选区几何、先冻结后遮罩不变式、100 次取消循环资源归零与权限降级测试。
//! 原生截图 OCR Task 4：GPUI 逻辑原点与冻结帧坐标匹配、Windows 真实抓屏本地手跑验证。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use ipaste_platform::capture::{
    is_too_small, match_frame, normalize_selection, to_physical_rect, CaptureError, DisplayFrame,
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

/// `match_frame` 只关心原点与缩放，像素缓冲用小尺寸占位以保持测试轻量。
fn frame_at(display_id: &str, origin: (i32, i32), size: (u32, u32), scale: f64) -> DisplayFrame {
    DisplayFrame {
        display_id: display_id.to_string(),
        physical_origin: origin,
        physical_size: size,
        scale_factor: scale,
        immutable_pixels: solid_rgba(4, 4, [7, 8, 9, 255]),
    }
}

#[test]
fn integer_mouse_pixels_round_trip_through_gpui_at_fractional_dpi() {
    for scale in [1.25_f32, 1.5, 1.75, 2.25] {
        for (first, end) in [(13, 49), (26, 71), (701, 2553), (3833, 3840)] {
            let start = first as f32 / scale;
            let extent = end as f32 / scale - start;
            let selection = LogicalSelection {
                display_id: "left".into(),
                left: start.into(),
                top: start.into(),
                width: extent.into(),
                height: extent.into(),
            };
            let rect = to_physical_rect(&selection, scale.into(), 3840, 3840);
            assert_eq!(
                (rect.x, rect.y, rect.width, rect.height),
                (first, first, end - first, end - first),
                "scale={scale}"
            );
        }
    }
}

#[test]
fn invalid_or_ambiguous_display_frames_never_start_a_capture() {
    let valid = frame_at("panel", (0, 0), (4, 4), 1.);
    let mut empty = valid.clone();
    empty.physical_size = (0, 4);
    empty.immutable_pixels = Arc::new(Vec::new());
    let second = frame_at("panel", (-4, 0), (4, 4), 1.25);
    for frames in [
        vec![valid.clone(), second],
        vec![empty],
        vec![frame_at("panel", (0, 0), (4, 4), f64::NAN)],
        vec![frame_at("panel", (0, 0), (4, 4), 0.)],
        vec![frame_at("", (0, 0), (4, 4), 1.)],
    ] {
        let mut coord = ScreenshotCoordinator::new(
            Arc::new(MarkerCapturePort {
                overlay_visible: Arc::new(AtomicBool::new(false)),
                frames,
            }),
            DEFAULT_MAX_SESSION_FRAME_BYTES,
        );
        assert!(coord.begin_session().is_err());
        assert_eq!(coord.active_frame_bytes(), 0);
    }
}

#[test]
fn invalid_or_extreme_origins_do_not_match_the_primary_monitor() {
    let frames = [frame_at("a", (0, 0), (20, 20), 1.)];
    assert_eq!(match_frame(&frames, (f32::NAN, 0.), 1.), None);
    assert_eq!(match_frame(&frames, (0., 0.), 0.), None);
    let extreme = [frame_at("b", (i32::MIN, 0), (20, 20), 1.)];
    assert_eq!(match_frame(&extreme, (4., 0.), 1.), None);
}

#[test]
fn single_display_scale_one() {
    let frames = vec![frame_at("primary", (0, 0), (1920, 1080), 1.0)];
    assert_eq!(match_frame(&frames, (0.0, 0.0), 1.0), Some(0));
}

#[test]
fn negative_origin_display() {
    let frames = vec![frame_at("left", (-1920, 0), (1920, 1080), 1.0)];
    assert_eq!(match_frame(&frames, (-1920.0, 0.0), 1.0), Some(0));
    // 原点差一整块屏宽，绝不能误命中
    assert_eq!(match_frame(&frames, (0.0, 0.0), 1.0), None);
}

#[test]
fn mixed_dpi_secondary_display() {
    // 主屏 100%：逻辑原点 (0,0)；副屏 150%：物理原点 (2560, 0)，逻辑原点 2560 / 1.5 ≈ 1706.67
    let frames = vec![
        frame_at("primary", (0, 0), (2560, 1440), 1.0),
        frame_at("secondary", (2560, 0), (2560, 1440), 1.5),
    ];
    assert_eq!(match_frame(&frames, (1706.67, 0.0), 1.5), Some(1));
}

#[test]
fn unmatched_origin_returns_none() {
    let frames = vec![frame_at("primary", (100, 100), (1280, 720), 1.0)];
    // 容差上界：两轴各差 2 物理像素仍视为同一显示器
    assert_eq!(match_frame(&frames, (102.0, 98.0), 1.0), Some(0));
    // 任一轴差 3 物理像素即超出容差
    assert_eq!(match_frame(&frames, (103.0, 100.0), 1.0), None);
    assert_eq!(match_frame(&frames, (100.0, 97.0), 1.0), None);
}

#[cfg(target_os = "windows")]
#[test]
#[ignore] // 真实抓屏：需要交互式桌面会话，仅本地手跑（不保存图像，只打印尺寸）
fn freezes_every_display_with_non_empty_frames() {
    use ipaste_platform::native_capture::XcapScreenshotPort;

    let frames = XcapScreenshotPort
        .freeze_displays()
        .expect("真实抓屏应成功");
    assert!(!frames.is_empty(), "至少应冻结一块显示器");

    for frame in &frames {
        let (width, height) = frame.physical_size;
        assert!(
            width > 0 && height > 0,
            "显示器 {} 尺寸非法",
            frame.display_id
        );
        assert_eq!(
            frame.expected_byte_len(),
            Some(frame.immutable_pixels.len()),
            "显示器 {} 像素缓冲长度与尺寸不符",
            frame.display_id
        );
        println!(
            "display_id=\"{}\" physical_origin=({},{}) physical_size={}x{} scale_factor={} bytes={}",
            frame.display_id,
            frame.physical_origin.0,
            frame.physical_origin.1,
            width,
            height,
            frame.scale_factor,
            frame.immutable_pixels.len()
        );
    }

    // 裁剪按 display_id 取第一块匹配帧：同型号显示器的友好名相同，id 只能靠物理原点区分，
    // 一旦重复，副屏上的选区会静默裁到主屏的像素。
    for (index, left) in frames.iter().enumerate() {
        for right in &frames[index + 1..] {
            assert_ne!(
                left.display_id, right.display_id,
                "显示器 id 必须两两不同：{:?} 与 {:?}",
                left.display_id, right.display_id
            );
        }
    }
}

#[test]
fn mixed_dpi_rounds_outward_and_clips_both_edges() {
    for (x, w, scale, left, width) in [
        (1.5, 8., 1.25, 1, 11),
        (9.5, -8., 1.25, 1, 11),
        (3., 8., 1.5, 4, 13),
        (-4., 12., 1.5, 0, 12),
        (1279., 40., 1.5, 1918, 2),
    ] {
        let sel = LogicalSelection {
            display_id: "secondary".into(),
            left: x,
            top: x,
            width: w,
            height: w,
        };
        let rect = to_physical_rect(&sel, scale, 1920, 1920);
        assert_eq!(
            (rect.x, rect.y, rect.width, rect.height),
            (left, left, width, width)
        );
    }
}
