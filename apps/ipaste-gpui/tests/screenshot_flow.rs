//! Task 8：截图流程编排集成测试。
//!
//! 全部用例只用带标记像素的假 `ScreenshotCapturePort`、临时目录与内存凭据库：
//! 不联网、不下载真实模型、不抓真实屏幕。
//!
//! 说明：gpui 测试平台只暴露一块显示器（`TestDisplay`，原点 (0,0)、1920x1080），
//! 因此「每个显示器一扇遮罩窗」在集成测试里只能验证为 1 扇；显示器到帧的
//! 多屏映射由 `plan_overlays` 的单元测试覆盖。

use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    px, AnyWindowHandle, AppContext as _, Modifiers, MouseButton, Point, TestAppContext,
    VisualTestContext, WindowHandle,
};
use ipaste_core::credentials::InMemoryCredentialStore;
use ipaste_core::error::AppError;
use ipaste_core::model::{ClipItem, OcrMode};
use ipaste_gpui::screenshot_ocr::SCREENSHOT_SESSION_TIMEOUT;
use ipaste_gpui::windows::ocr_overlay::OcrOverlayWindow;
use ipaste_gpui::windows::settings::{SettingsSection, SettingsWindow};
use ipaste_gpui::{AppBootstrap, AppContext, NativeAppConfig, ScreenshotFlow, ScreenshotFlowView};
use ipaste_ocr::installer::sha256_hex;
use ipaste_platform::capture::{CaptureError, DisplayFrame, ScreenshotCapturePort};
use ipaste_platform::instance::LegacyProcessProbe;
use ipaste_platform::permissions::StaticPermissionPort;
use ipaste_platform::ports::{
    NoopClipboardPort, NoopHotkeyPort, NoopPastePort, NoopScreenCapturePort, PlatformPorts,
};
use tempfile::TempDir;

struct FixedLegacyProbe;

impl LegacyProcessProbe for FixedLegacyProbe {
    fn is_legacy_process_running(
        &self,
        _data_root: &Path,
        _legacy_identity: &str,
    ) -> Result<bool, AppError> {
        Ok(false)
    }
}

const MARKER: [u8; 4] = [0x12, 0x34, 0x56, 0xFF];

/// 假抓屏端口：返回预置的两帧（原点不同）。
struct MarkerPort {
    frames: Vec<DisplayFrame>,
}

impl ScreenshotCapturePort for MarkerPort {
    fn freeze_displays(&self) -> Result<Vec<DisplayFrame>, CaptureError> {
        Ok(self.frames.clone())
    }
}

fn marker_frame(
    display_id: &str,
    origin: (i32, i32),
    physical_size: (u32, u32),
    scale_factor: f64,
) -> DisplayFrame {
    DisplayFrame {
        display_id: display_id.to_string(),
        physical_origin: origin,
        physical_size,
        scale_factor,
        immutable_pixels: Arc::new(
            MARKER.repeat(physical_size.0 as usize * physical_size.1 as usize),
        ),
    }
}

/// 两帧：主屏与 gpui 测试显示器的逻辑矩形一致（原点 (0,0)、1920x1080、缩放 1），
/// 副屏在右侧、缩放 1.25；测试平台只暴露主屏，因此只有第一帧会得到遮罩窗。
fn two_frames() -> Vec<DisplayFrame> {
    vec![
        marker_frame("display-a", (0, 0), (1920, 1080), 1.0),
        marker_frame("display-b", (2400, 0), (1600, 900), 1.25),
    ]
}

/// 预置一个模式的三个模型文件与清单缓存，使 `paddle_model_status` 判定为已安装。
fn seed_installed_models(ocr_root: &Path, mode: OcrMode) {
    let dir = ocr_root.join("paddle").join(mode.as_db_str());
    fs::create_dir_all(&dir).unwrap();
    let mut files = Vec::new();
    for name in ["det.mnn", "rec.mnn", "ppocr_keys_v5.txt"] {
        let bytes = format!("fake-model:{name}").into_bytes();
        fs::write(dir.join(name), &bytes).unwrap();
        files.push(serde_json::json!({
            "name": name,
            "relativePath": format!("paddle/{}/{}", mode.as_db_str(), name),
            "role": "model",
            "size": bytes.len(),
            "sha256": sha256_hex(&bytes),
        }));
    }
    let manifest = serde_json::json!({
        "engine": "paddle",
        "version": "test-fixture",
        "target": "windows-x86_64",
        "baseUrl": "https://example.invalid/paddle/",
        "files": files,
    });
    fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
}

/// 记录结果窗交接的闭包。
#[derive(Default)]
struct HandoffLog {
    clips: Vec<ClipItem>,
    pngs: Vec<Vec<u8>>,
    hide_calls: usize,
    restore_calls: usize,
}

struct Fixture {
    _dir: TempDir,
    app_ctx: AppContext,
}

fn start_fixture() -> Fixture {
    fixture_with_frames(two_frames())
}

fn fixture_with_frames(frames: Vec<DisplayFrame>) -> Fixture {
    let dir = TempDir::new().unwrap();
    let ports = PlatformPorts {
        credentials: Arc::new(InMemoryCredentialStore::new()),
        legacy_probe: Arc::new(FixedLegacyProbe),
        clipboard: Arc::new(NoopClipboardPort),
        paste: Arc::new(NoopPastePort),
        hotkeys: Arc::new(NoopHotkeyPort),
        screen_capture: Arc::new(NoopScreenCapturePort),
        screenshot: Arc::new(MarkerPort { frames }),
        permissions: Arc::new(StaticPermissionPort::default()),
    };
    let config = NativeAppConfig::preview_isolated(dir.path().to_path_buf());
    let app_ctx = AppBootstrap::start(config, ports).expect("隔离上下文应启动成功");
    seed_installed_models(&app_ctx.paths().ocr_dir, OcrMode::Fast);
    Fixture { _dir: dir, app_ctx }
}

fn new_flow(
    cx: &mut gpui::App,
    app_ctx: &AppContext,
    log: Rc<RefCell<HandoffLog>>,
) -> gpui::Entity<ScreenshotFlowView> {
    let settings = app_ctx
        .commands()
        .snapshot()
        .recv()
        .expect("snapshot")
        .settings;
    let hide = {
        let log = log.clone();
        Rc::new(move |_cx: &mut gpui::App| {
            log.borrow_mut().hide_calls += 1;
            true
        })
    };
    let restore = {
        let log = log.clone();
        Rc::new(move |_cx: &mut gpui::App| {
            log.borrow_mut().restore_calls += 1;
        })
    };
    let open_result: ipaste_gpui::screenshot_ocr::OcrResultOpener = {
        let log = log.clone();
        Rc::new(
            move |_cx: &mut gpui::App, _settings, _language, clip: ClipItem, png: Vec<u8>| {
                log.borrow_mut().clips.push(clip);
                log.borrow_mut().pngs.push(png);
            },
        )
    };
    cx.new(|_| {
        ScreenshotFlowView::new(
            app_ctx.commands(),
            settings,
            None,
            hide,
            restore,
            open_result,
        )
    })
}

fn overlay_windows(cx: &gpui::App) -> Vec<WindowHandle<OcrOverlayWindow>> {
    cx.windows()
        .into_iter()
        .filter_map(|handle| handle.downcast::<OcrOverlayWindow>())
        .collect()
}

/// 推进测试时钟并等待后台线程把结果送回 GPUI。
fn wait_until(cx: &mut TestAppContext, mut pred: impl FnMut(&mut TestAppContext) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        if pred(cx) {
            return;
        }
        assert!(Instant::now() < deadline, "等待截图流程状态超时");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// 等待流程进入选区状态并返回会话 id。
fn wait_for_selecting(cx: &mut TestAppContext, flow: &gpui::Entity<ScreenshotFlowView>) -> u64 {
    let mut session_id = 0;
    wait_until(cx, |cx| match flow_state(cx, flow) {
        ScreenshotFlow::Selecting { session_id: id, .. } => {
            session_id = id;
            cx.update(|app| overlay_windows(app).len()) == 1
        }
        _ => false,
    });
    session_id
}

/// 在遮罩窗上拖出 40x16 的选区。
fn drag_select(ocx: &mut VisualTestContext) {
    ocx.simulate_mouse_down(
        Point::new(px(10.), px(4.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    ocx.simulate_mouse_up(
        Point::new(px(50.), px(20.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    ocx.run_until_parked();
}

fn flow_state(cx: &mut TestAppContext, flow: &gpui::Entity<ScreenshotFlowView>) -> ScreenshotFlow {
    cx.update(|window_cx| flow.read(window_cx).state)
}

fn select_first_overlay(
    cx: &mut TestAppContext,
    f: &Fixture,
    log: Rc<RefCell<HandoffLog>>,
) -> (gpui::Entity<ScreenshotFlowView>, VisualTestContext) {
    let flow = cx.update(|app| new_flow(app, &f.app_ctx, log));
    cx.update(|app| ipaste_gpui::screenshot_ocr::start_screenshot_ocr(app, &flow));
    wait_for_selecting(cx, &flow);
    let overlay = cx.update(|app| overlay_windows(app)[0].into());
    (flow, VisualTestContext::from_window(overlay, cx))
}

#[gpui::test]
fn small_drag_cancels_without_crop_error_and_restores_panel(cx: &mut TestAppContext) {
    let f = start_fixture();
    let log = Rc::new(RefCell::new(HandoffLog::default()));
    let (flow, mut ocx) = select_first_overlay(cx, &f, log.clone());
    ocx.simulate_mouse_down(
        Point::new(px(10.), px(10.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    ocx.simulate_mouse_up(
        Point::new(px(15.), px(45.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    wait_until(cx, |cx| flow_state(cx, &flow) == ScreenshotFlow::Idle);
    assert_eq!(cx.update(|app| flow.read(app).last_error.clone()), None);
    assert_eq!(log.borrow().restore_calls, 1);
    assert!(log.borrow().clips.is_empty());
}

#[gpui::test]
fn blur_during_drag_discards_the_old_release_even_after_refocus(cx: &mut TestAppContext) {
    let f = start_fixture();
    let log = Rc::new(RefCell::new(HandoffLog::default()));
    let (flow, mut ocx) = select_first_overlay(cx, &f, log.clone());
    ocx.update(|window, _| window.activate_window());
    ocx.run_until_parked();
    ocx.simulate_mouse_down(
        Point::new(px(10.), px(10.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    ocx.deactivate_window();
    ocx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(100));
    ocx.update(|window, _| window.activate_window());
    ocx.run_until_parked();
    ocx.simulate_mouse_up(
        Point::new(px(110.), px(110.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    cx.executor().advance_clock(Duration::from_millis(500));
    cx.run_until_parked();
    assert!(matches!(
        flow_state(cx, &flow),
        ScreenshotFlow::Selecting { .. }
    ));
    assert!(log.borrow().clips.is_empty());
    drag_select(&mut ocx);
    wait_until(cx, |cx| flow_state(cx, &flow) == ScreenshotFlow::Idle);
    assert_eq!(log.borrow().clips.len(), 1);
    assert_eq!(log.borrow().clips[0].preview_text, "40 x 16");
}

#[gpui::test]
fn new_foreground_window_keeps_focus_when_selection_is_abandoned(cx: &mut TestAppContext) {
    let f = start_fixture();
    let log = Rc::new(RefCell::new(HandoffLog::default()));
    let (flow, mut ocx) = select_first_overlay(cx, &f, log.clone());
    ocx.update(|window, _| window.activate_window());
    ocx.run_until_parked();
    let settings = cx
        .update(|app| {
            ipaste_gpui::app::open_settings_window_at(
                app,
                None,
                None,
                ipaste_gpui::windows::settings::SettingsSection::General,
            )
        })
        .unwrap();
    settings
        .update(cx, |_, window, _| window.activate_window())
        .unwrap();
    cx.run_until_parked();
    wait_until(cx, |cx| flow_state(cx, &flow) == ScreenshotFlow::Idle);
    assert!(cx.update(|app| overlay_windows(app).is_empty()));
    assert!(settings
        .update(cx, |_, window, _| window.is_window_active())
        .unwrap());
    assert_eq!(
        log.borrow().restore_calls,
        0,
        "do not steal focus from settings"
    );
    assert!(log.borrow().clips.is_empty());
    assert!(!f
        .app_ctx
        .commands()
        .cancel_active_screenshot_async()
        .recv()
        .unwrap());
}

#[gpui::test]
fn inactive_overlay_rejects_late_drag_during_the_blur_grace_period(cx: &mut TestAppContext) {
    let f = start_fixture();
    let log = Rc::new(RefCell::new(HandoffLog::default()));
    let (flow, mut ocx) = select_first_overlay(cx, &f, log.clone());
    ocx.update(|window, _| window.activate_window());
    ocx.run_until_parked();
    ocx.deactivate_window();
    drag_select(&mut ocx);
    wait_until(cx, |cx| flow_state(cx, &flow) == ScreenshotFlow::Idle);
    assert!(log.borrow().clips.is_empty());
    assert_eq!(log.borrow().restore_calls, 1);
}

#[gpui::test]
fn viewport_change_cannot_crop_a_stretched_frame(cx: &mut TestAppContext) {
    let f = start_fixture();
    let log = Rc::new(RefCell::new(HandoffLog::default()));
    let (flow, mut ocx) = select_first_overlay(cx, &f, log.clone());
    ocx.simulate_mouse_down(
        Point::new(px(15.), px(45.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    ocx.simulate_resize(gpui::size(px(1080.), px(1920.)));
    ocx.run_until_parked();
    wait_until(cx, |cx| flow_state(cx, &flow) == ScreenshotFlow::Idle);
    assert_eq!(
        cx.update(|app| flow.read(app).last_error.clone())
            .as_deref(),
        Some("显示器布局已变化，请重试")
    );
    assert!(log.borrow().clips.is_empty());
    assert_eq!(log.borrow().restore_calls, 1);
    assert!(cx.update(|app| overlay_windows(app).is_empty()));
}

#[gpui::test]
fn missing_display_reports_topology_change_and_releases_frames(cx: &mut TestAppContext) {
    let f = fixture_with_frames(vec![marker_frame("removed", (-32, 0), (32, 32), 1.)]);
    let log = Rc::new(RefCell::new(HandoffLog::default()));
    let flow = cx.update(|app| new_flow(app, &f.app_ctx, log.clone()));
    cx.update(|app| ipaste_gpui::screenshot_ocr::start_screenshot_ocr(app, &flow));
    wait_until(cx, |cx| flow_state(cx, &flow) == ScreenshotFlow::Idle);
    assert_eq!(
        cx.update(|app| flow.read(app).last_error.clone())
            .as_deref(),
        Some("显示器布局已变化，请重试")
    );
    assert_eq!(log.borrow().restore_calls, 1);
    assert!(cx.update(|app| overlay_windows(app).is_empty()));
    assert!(!f
        .app_ctx
        .commands()
        .cancel_active_screenshot_async()
        .recv()
        .unwrap());
}

#[gpui::test]
fn high_dpi_reverse_drag_saves_exact_source_pixels(cx: &mut TestAppContext) {
    let mut frame = marker_frame("scaled", (0, 0), (2880, 1620), 1.5);
    let pixels = Arc::make_mut(&mut frame.immutable_pixels);
    let first = (17 * 2880 + 13) * 4;
    pixels[first..first + 4].copy_from_slice(&[1, 2, 3, 255]);
    let f = fixture_with_frames(vec![frame]);
    let log = Rc::new(RefCell::new(HandoffLog::default()));
    let (flow, mut ocx) = select_first_overlay(cx, &f, log.clone());
    let p = |x: f32, y: f32| Point::new(px(x / 1.5), px(y / 1.5));
    ocx.simulate_mouse_down(p(56., 49.), MouseButton::Left, Modifiers::default());
    ocx.simulate_mouse_up(p(13., 17.), MouseButton::Left, Modifiers::default());
    wait_until(cx, |cx| flow_state(cx, &flow) == ScreenshotFlow::Idle);
    let log = log.borrow();
    assert_eq!(log.clips[0].preview_text, "43 x 32");
    let png = image::load_from_memory(&log.pngs[0]).unwrap().to_rgba8();
    assert_eq!(png.dimensions(), (43, 32));
    assert_eq!(png.get_pixel(0, 0).0, [1, 2, 3, 255]);
    assert_eq!(log.restore_calls, 0);
}

#[gpui::test]
fn start_opens_one_overlay_per_frame_and_escape_cancels(cx: &mut TestAppContext) {
    let f = start_fixture();
    let log = HandoffLog::default();
    let log = Rc::new(RefCell::new(log));
    let flow = cx.update(|app| new_flow(app, &f.app_ctx, log.clone()));

    cx.update(|app| ipaste_gpui::screenshot_ocr::start_screenshot_ocr(app, &flow));

    // 冻结帧全部就绪后才创建遮罩窗；测试平台只有一块显示器，故只有匹配的那帧得到一扇
    wait_until(cx, |cx| {
        cx.update(|app| overlay_windows(app).len()) == 1
            && flow_state(cx, &flow)
                == (ScreenshotFlow::Selecting {
                    session_id: 1,
                    restore_panel: true,
                })
    });
    cx.update(|app| {
        let overlays = overlay_windows(app);
        assert_eq!(
            overlays.len(),
            1,
            "测试平台只有一块显示器，只应有一扇遮罩窗"
        );
        assert_eq!(log.borrow().hide_calls, 1, "开始前应隐藏主面板");
        assert_eq!(log.borrow().restore_calls, 0);
    });

    let overlay: AnyWindowHandle = cx.update(|app| overlay_windows(app)[0].into());
    let mut ocx = VisualTestContext::from_window(overlay, cx);
    ocx.simulate_keystrokes("escape");
    cx.run_until_parked();

    wait_until(cx, |cx| {
        cx.update(|app| overlay_windows(app).is_empty())
            && flow_state(cx, &flow) == ScreenshotFlow::Idle
    });
    {
        let log = log.borrow();
        assert_eq!(log.restore_calls, 1, "取消后应恢复主面板");
        assert!(log.clips.is_empty(), "取消不得写入历史");
    }

    // 会话已释放：可以再次开始新的截图会话
    cx.update(|app| ipaste_gpui::screenshot_ocr::start_screenshot_ocr(app, &flow));
    wait_until(cx, |cx| {
        matches!(
            flow_state(cx, &flow),
            ScreenshotFlow::Selecting { session_id: 2, .. }
        )
    });
}

#[gpui::test]
fn overlay_deactivation_cancels_the_flow(cx: &mut TestAppContext) {
    let f = start_fixture();
    let log = Rc::new(RefCell::new(HandoffLog::default()));
    let flow = cx.update(|app| new_flow(app, &f.app_ctx, log.clone()));

    cx.update(|app| ipaste_gpui::screenshot_ocr::start_screenshot_ocr(app, &flow));
    let _ = wait_for_selecting(cx, &flow);

    // 用户把焦点切到别处（另一应用或窗口夺走系统焦点）：遮罩窗变为非活动。
    // 经测试平台的真实激活状态变化驱动，与线上 `on_active_status_change` 同一路径。
    let overlay: AnyWindowHandle = cx.update(|app| overlay_windows(app)[0].into());
    let mut ocx = VisualTestContext::from_window(overlay, cx);
    // 测试平台不会因打开窗口而激活它：先模拟系统把焦点交给遮罩窗，再模拟焦点被夺走
    ocx.update(|window, _| window.activate_window());
    ocx.run_until_parked();
    // 宽限时间远未到：仅失活不得立即取消
    assert!(
        matches!(flow_state(cx, &flow), ScreenshotFlow::Selecting { .. }),
        "遮罩窗处于激活状态时不得取消"
    );
    ocx.deactivate_window();
    drop(ocx);
    wait_until(cx, |cx| {
        cx.update(|app| overlay_windows(app).is_empty())
            && flow_state(cx, &flow) == ScreenshotFlow::Idle
    });
    assert_eq!(log.borrow().restore_calls, 1, "焦点丢失取消后应恢复主面板");
    assert!(log.borrow().clips.is_empty(), "焦点丢失取消不得写入历史");
}

#[gpui::test]
fn confirmed_selection_crops_and_hands_off_to_result_window(cx: &mut TestAppContext) {
    let f = start_fixture();
    let log = Rc::new(RefCell::new(HandoffLog::default()));
    let flow = cx.update(|app| new_flow(app, &f.app_ctx, log.clone()));

    cx.update(|app| ipaste_gpui::screenshot_ocr::start_screenshot_ocr(app, &flow));
    let _ = wait_for_selecting(cx, &flow);

    let overlay: AnyWindowHandle = cx.update(|app| overlay_windows(app)[0].into());
    let mut ocx = VisualTestContext::from_window(overlay, cx);
    drag_select(&mut ocx);

    // 确认后立刻关闭全部遮罩窗
    cx.update(|app| assert!(overlay_windows(app).is_empty(), "确认后遮罩窗应全部关闭"));

    wait_until(cx, |cx| flow_state(cx, &flow) == ScreenshotFlow::Idle);
    let log = log.borrow();
    assert_eq!(log.clips.len(), 1, "截图应作为图片片段写入历史");
    assert_eq!(log.pngs.len(), 1, "应向结果窗交接一次");
    assert_eq!(log.clips[0].clip_type, "image");
    assert_eq!(log.clips[0].preview_text, "40 x 16");
    let decoded = image::load_from_memory(&log.pngs[0]).expect("交接的 PNG 应可解码");
    assert_eq!((decoded.width(), decoded.height()), (40, 16));
    assert_eq!(
        decoded.to_rgba8().get_pixel(5, 5).0,
        MARKER,
        "像素应来自冻结帧"
    );
    assert_eq!(log.restore_calls, 0, "成功路径不恢复主面板");
}

/// 裁剪失败（会话被外部释放）时流程仍回到 Idle、给出错误且不残留遮罩窗，而不是卡死。
#[gpui::test]
fn crop_failure_returns_to_idle_without_stuck_overlays(cx: &mut TestAppContext) {
    let f = start_fixture();
    let log = Rc::new(RefCell::new(HandoffLog::default()));
    let flow = cx.update(|app| new_flow(app, &f.app_ctx, log.clone()));

    cx.update(|app| ipaste_gpui::screenshot_ocr::start_screenshot_ocr(app, &flow));
    let _session_id = wait_for_selecting(cx, &flow);

    // 模拟外部释放会话：裁剪将失败
    assert!(f
        .app_ctx
        .commands()
        .cancel_active_screenshot_async()
        .recv()
        .expect("释放活动会话"));

    let overlay: AnyWindowHandle = cx.update(|app| overlay_windows(app)[0].into());
    let mut ocx = VisualTestContext::from_window(overlay, cx);
    drag_select(&mut ocx);

    wait_until(cx, |cx| {
        cx.update(|app| overlay_windows(app).is_empty())
            && flow_state(cx, &flow) == ScreenshotFlow::Idle
    });
    let log = log.borrow();
    assert!(log.clips.is_empty(), "裁剪失败不得写入历史");
    assert_eq!(
        cx.update(|app| flow.read(app).last_error.clone()),
        Some("截图失败，请重试".to_string()),
        "应给出错误提示"
    );
}

/// 模型未安装时不抓屏，直接打开设置页的 OCR 分区。
#[gpui::test]
fn missing_models_opens_settings_without_freezing(cx: &mut TestAppContext) {
    let f = start_fixture();
    // 删除预置模型，使状态变为未安装
    std::fs::remove_dir_all(f.app_ctx.paths().ocr_dir.join("paddle")).unwrap();

    let log = Rc::new(RefCell::new(HandoffLog::default()));
    let flow = cx.update(|app| new_flow(app, &f.app_ctx, log.clone()));

    cx.update(|app| ipaste_gpui::screenshot_ocr::start_screenshot_ocr(app, &flow));

    wait_until(cx, |cx| {
        cx.read(|app| {
            app.windows()
                .iter()
                .filter_map(|handle| handle.downcast::<SettingsWindow>())
                .any(|handle| {
                    handle
                        .read(app)
                        .map(|view| view.active_section == SettingsSection::Ocr)
                        .unwrap_or(false)
                })
        }) && flow_state(cx, &flow) == ScreenshotFlow::Idle
    });
    assert!(
        cx.update(|app| overlay_windows(app).is_empty()),
        "模型缺失时不得打开遮罩窗"
    );
    assert_eq!(log.borrow().hide_calls, 0, "模型缺失时不得隐藏主面板");
}

/// 遮罩窗始终没有得到系统焦点（例如 Windows 拒绝前台激活）时，流程不得自行结束：
/// 5 分钟会话超时才是兜底，期间遮罩窗保持打开、鼠标拖拽照常可用。
#[gpui::test]
fn overlays_that_never_activate_keep_the_flow_alive(cx: &mut TestAppContext) {
    let f = start_fixture();
    let log = Rc::new(RefCell::new(HandoffLog::default()));
    let flow = cx.update(|app| new_flow(app, &f.app_ctx, log.clone()));

    cx.update(|app| ipaste_gpui::screenshot_ocr::start_screenshot_ocr(app, &flow));
    let _ = wait_for_selecting(cx, &flow);

    // 远远越过失活宽限时间，且全程没有任何激活事件
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    assert_eq!(
        flow_state(cx, &flow),
        ScreenshotFlow::Selecting {
            session_id: 1,
            restore_panel: true,
        },
        "遮罩从未激活时不得因失活宽限而取消"
    );
    assert_eq!(
        cx.update(|app| overlay_windows(app).len()),
        1,
        "遮罩窗应保持打开"
    );
    assert_eq!(log.borrow().restore_calls, 0);
    assert_eq!(log.borrow().hide_calls, 1);

    // 鼠标拖拽选区仍然可用：确认后正常交接结果窗
    let overlay: AnyWindowHandle = cx.update(|app| overlay_windows(app)[0].into());
    let mut ocx = VisualTestContext::from_window(overlay, cx);
    drag_select(&mut ocx);
    wait_until(cx, |cx| flow_state(cx, &flow) == ScreenshotFlow::Idle);
    assert_eq!(log.borrow().clips.len(), 1, "未激活的遮罩也应能完成选区");
}

/// 会话超时：到达 `SCREENSHOT_SESSION_TIMEOUT` 后按取消收尾，释放会话、关闭遮罩并恢复主面板。
#[gpui::test]
fn session_timeout_cancels_and_restores_panel(cx: &mut TestAppContext) {
    let f = start_fixture();
    let log = Rc::new(RefCell::new(HandoffLog::default()));
    let flow = cx.update(|app| new_flow(app, &f.app_ctx, log.clone()));

    cx.update(|app| ipaste_gpui::screenshot_ocr::start_screenshot_ocr(app, &flow));
    let _session_id = wait_for_selecting(cx, &flow);

    cx.executor()
        .advance_clock(SCREENSHOT_SESSION_TIMEOUT + Duration::from_secs(1));
    cx.run_until_parked();

    wait_until(cx, |cx| {
        cx.update(|app| overlay_windows(app).is_empty())
            && flow_state(cx, &flow) == ScreenshotFlow::Idle
    });
    {
        let log = log.borrow();
        assert_eq!(log.restore_calls, 1, "超时取消后应恢复主面板");
        assert!(log.clips.is_empty(), "超时不得写入历史");
    }

    // 会话已释放：可以直接开始新的截图会话
    // 超时后会话应已释放：可以直接重新冻结屏幕
    let session = f
        .app_ctx
        .commands()
        .begin_screenshot()
        .recv()
        .expect("超时后应能重新冻结屏幕");
    assert!(session.session_id > 0);
    assert!(f
        .app_ctx
        .commands()
        .cancel_active_screenshot_async()
        .recv()
        .expect("清理测试会话"));
}

/// 另一方留下的孤儿会话：冻结报并发冲突后流程收回孤儿会话、恢复主面板并回到空闲，
/// 之后的截图请求可以正常冻结。
#[gpui::test]
fn orphaned_session_is_reclaimed_and_flow_recovers(cx: &mut TestAppContext) {
    let f = start_fixture();
    // 流程之外的一次冻结（例如上一次请求的任务未被等待）：会话被登记并保持活动
    let orphan = f.app_ctx.commands().begin_screenshot();
    assert!(orphan.recv().expect("孤儿会话应冻结成功").session_id > 0);

    let log = Rc::new(RefCell::new(HandoffLog::default()));
    let flow = cx.update(|app| new_flow(app, &f.app_ctx, log.clone()));

    cx.update(|app| ipaste_gpui::screenshot_ocr::start_screenshot_ocr(app, &flow));

    wait_until(cx, |cx| {
        cx.update(|app| overlay_windows(app).is_empty())
            && flow_state(cx, &flow) == ScreenshotFlow::Idle
    });
    assert_eq!(log.borrow().hide_calls, 1, "冻结前仍会隐藏主面板");
    assert_eq!(log.borrow().restore_calls, 1, "冻结失败后应恢复主面板");
    assert!(log.borrow().clips.is_empty());
    assert_eq!(
        cx.update(|app| flow.read(app).last_error.clone()),
        Some("已有进行中的截图会话，请重试".to_string())
    );

    // 孤儿会话已被收回：再次开始流程应正常进入选区状态
    cx.update(|app| ipaste_gpui::screenshot_ocr::start_screenshot_ocr(app, &flow));
    wait_until(cx, |cx| {
        matches!(
            flow_state(cx, &flow),
            ScreenshotFlow::Selecting { session_id: 2, .. }
        )
    });
}

// —— 预检按选中的引擎分流 ——

/// 把默认识别引擎切到 OpenAI 兼容，并（可选）配置一个接口。
fn select_cloud_engine(app_ctx: &AppContext, configure_profile: bool) {
    use ipaste_core::model::{CloudOcrPromptMessage, OcrEngine, OpenaiOcrProfile};
    let commands = app_ctx.commands();
    commands
        .update_settings(ipaste_core::model::SettingsPatch {
            ocr_engine: Some(OcrEngine::Openai),
            ..Default::default()
        })
        .recv()
        .expect("切换默认引擎");
    if configure_profile {
        commands
            .save_openai_ocr_profile(
                OpenaiOcrProfile {
                    id: String::new(),
                    name: "Test".to_string(),
                    base_url: "http://127.0.0.1:9".to_string(),
                    model: "vision-test".to_string(),
                    api_key: "sk-test".to_string(),
                    has_api_key: true,
                },
                Some(vec![CloudOcrPromptMessage {
                    role: "user".to_string(),
                    content: "Read the image".to_string(),
                }]),
            )
            .recv()
            .expect("保存接口配置");
    }
}

/// 选中 OpenAI 兼容引擎且接口已配置时，即使本地模型未安装也直接进入截图：
/// 云端识别不需要本地模型，不得把用户带到设置页。
#[gpui::test]
fn cloud_engine_configured_skips_model_check_and_opens_overlay(cx: &mut TestAppContext) {
    let f = start_fixture();
    std::fs::remove_dir_all(f.app_ctx.paths().ocr_dir.join("paddle")).unwrap();
    select_cloud_engine(&f.app_ctx, true);

    let log = Rc::new(RefCell::new(HandoffLog::default()));
    let flow = cx.update(|app| new_flow(app, &f.app_ctx, log.clone()));
    cx.update(|app| ipaste_gpui::screenshot_ocr::start_screenshot_ocr(app, &flow));

    let _ = wait_for_selecting(cx, &flow);
    assert_eq!(log.borrow().hide_calls, 1, "进入截图前应隐藏主面板");
    assert!(
        cx.update(|app| {
            !app.windows()
                .iter()
                .any(|handle| handle.downcast::<SettingsWindow>().is_some())
        }),
        "已配置云端接口时不得打开设置页"
    );
}

/// 选中 OpenAI 兼容引擎但没有可用接口时，不抓屏，去设置页让用户配置接口。
#[gpui::test]
fn cloud_engine_unconfigured_opens_settings_without_freezing(cx: &mut TestAppContext) {
    let f = start_fixture();
    // 本地模型保持已安装：证明预检看的是选中的引擎，而不是本地模型
    select_cloud_engine(&f.app_ctx, false);

    let log = Rc::new(RefCell::new(HandoffLog::default()));
    let flow = cx.update(|app| new_flow(app, &f.app_ctx, log.clone()));
    cx.update(|app| ipaste_gpui::screenshot_ocr::start_screenshot_ocr(app, &flow));

    wait_until(cx, |cx| {
        flow_state(cx, &flow) == ScreenshotFlow::Idle
            && cx.update(|app| {
                app.windows()
                    .iter()
                    .filter_map(|handle| handle.downcast::<SettingsWindow>())
                    .any(|handle| {
                        handle
                            .read(app)
                            .map(|view| view.active_section == SettingsSection::Ocr)
                            .unwrap_or(false)
                    })
            })
    });
    assert!(
        cx.update(|app| overlay_windows(app).is_empty()),
        "云端接口未配置时不得打开遮罩窗"
    );
    assert_eq!(log.borrow().hide_calls, 0);
}

/// 同一次运行中在设置页切换引擎后，下一次截图交给结果窗的必须是最新设置：
/// 用户先以本地引擎启动、随后切到 OpenAI 兼容，结果窗不能仍拿着启动时的旧设置。
#[gpui::test]
fn result_window_receives_the_latest_settings_after_an_engine_change(cx: &mut TestAppContext) {
    let f = start_fixture();
    // 启动时的设置：默认本地引擎
    let startup = f.app_ctx.commands().snapshot().recv().unwrap().settings;
    assert_eq!(startup.ocr_engine, ipaste_core::model::OcrEngine::Local);

    let received = Rc::new(RefCell::new(
        None::<(
            ipaste_core::model::AppSettings,
            ipaste_ocr::types::OcrLanguage,
        )>,
    ));
    let hide = Rc::new(|_cx: &mut gpui::App| true);
    let restore = Rc::new(|_cx: &mut gpui::App| {});
    let open_result: ipaste_gpui::screenshot_ocr::OcrResultOpener = {
        let received = Rc::clone(&received);
        Rc::new(
            move |_cx: &mut gpui::App, settings, language, _clip, _png| {
                *received.borrow_mut() = Some((settings.clone(), language));
            },
        )
    };
    let flow = cx.new(|_| {
        ScreenshotFlowView::new(
            f.app_ctx.commands(),
            startup,
            None,
            hide,
            restore,
            open_result,
        )
    });

    // 运行中切换到 OpenAI 兼容并配置接口
    select_cloud_engine(&f.app_ctx, true);
    let commands = f.app_ctx.commands();
    commands
        .update_ocr_language_preference("ja".into())
        .recv()
        .unwrap();
    let latest = commands.settings().recv().unwrap();
    #[cfg(target_os = "windows")]
    cx.update(|app| {
        ipaste_gpui::screenshot_ocr::trigger_screenshot_ocr(app, &flow, &commands, &latest, None)
    });
    #[cfg(not(target_os = "windows"))]
    cx.update(|app| {
        flow.update(app, |view, _cx| view.apply_settings(&latest));
        ipaste_gpui::screenshot_ocr::start_screenshot_ocr(app, &flow);
    });

    let _ = wait_for_selecting(cx, &flow);
    let overlay: AnyWindowHandle = cx.update(|app| overlay_windows(app)[0].into());
    let mut ocx = VisualTestContext::from_window(overlay, cx);
    drag_select(&mut ocx);

    wait_until(cx, |_| received.borrow().is_some());
    let (used, language) = received.borrow().clone().expect("结果窗应收到设置");
    let expected = if cfg!(target_os = "windows") {
        ipaste_ocr::types::OcrLanguage::Ja
    } else {
        ipaste_ocr::types::OcrLanguage::Auto
    };
    assert_eq!(language, expected);
    assert_eq!(
        used.ocr_engine,
        ipaste_core::model::OcrEngine::Openai,
        "结果窗必须拿到切换后的引擎，而不是启动时的设置"
    );
    assert!(used.cloud_ocr.configured);
}
