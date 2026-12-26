//! Task 5：OCR 运行时命令集成测试。
//!
//! 全部用例只用带标记像素的假 `ScreenshotCapturePort`、临时目录与内存凭据库：
//! 不联网、不下载真实模型、不抓真实屏幕。

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
use ipaste_core::credentials::InMemoryCredentialStore;
use ipaste_core::error::AppError;
use ipaste_core::events::AppEvent;
use ipaste_core::model::{CollectionKind, OcrMode};
use ipaste_core::util::hash_bytes;
use ipaste_gpui::{AppBootstrap, AppContext, NativeAppConfig};
use ipaste_ocr::installer::sha256_hex;
use ipaste_ocr::types::{OcrEngineId, OcrError, OcrLanguage, OcrResult};
use ipaste_platform::capture::{
    CaptureError, DisplayFrame, LogicalSelection, ScreenshotCapturePort,
};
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

/// 标记色：裁剪结果首像素必须等于它，证明像素来自冻结帧而非实时屏幕。
const MARKER: [u8; 4] = [0x12, 0x34, 0x56, 0xFF];
const FRAME_WIDTH: u32 = 64;
const FRAME_HEIGHT: u32 = 32;
const PRIMARY_DISPLAY: &str = "display-a";

/// 假抓屏端口：返回预置冻结帧，并统计 `freeze_displays` 调用次数。
struct MarkerPort {
    frames: Vec<DisplayFrame>,
    freeze_calls: Arc<AtomicUsize>,
}

impl ScreenshotCapturePort for MarkerPort {
    fn freeze_displays(&self) -> Result<Vec<DisplayFrame>, CaptureError> {
        self.freeze_calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.frames.clone())
    }
}

fn marker_frame(display_id: &str) -> DisplayFrame {
    DisplayFrame {
        display_id: display_id.to_string(),
        physical_origin: (0, 0),
        physical_size: (FRAME_WIDTH, FRAME_HEIGHT),
        scale_factor: 1.0,
        immutable_pixels: Arc::new(MARKER.repeat((FRAME_WIDTH * FRAME_HEIGHT) as usize)),
    }
}

/// 覆盖整帧的逻辑选区。
fn full_frame_selection(display_id: &str) -> LogicalSelection {
    LogicalSelection {
        display_id: display_id.to_string(),
        left: 0.0,
        top: 0.0,
        width: FRAME_WIDTH as f64,
        height: FRAME_HEIGHT as f64,
    }
}

/// 64x32 的标记色 PNG（作为识别输入与图片片段载荷）。
fn marker_png() -> Vec<u8> {
    let rgba = MARKER.repeat((FRAME_WIDTH * FRAME_HEIGHT) as usize);
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(&rgba, FRAME_WIDTH, FRAME_HEIGHT, ExtendedColorType::Rgba8)
        .expect("encode marker png");
    png
}

fn decode_png(png: &[u8]) -> (u32, u32, [u8; 4]) {
    let decoded = image::load_from_memory(png)
        .expect("裁剪结果应是可解码 PNG")
        .to_rgba8();
    (decoded.width(), decoded.height(), decoded.get_pixel(0, 0).0)
}

/// 断言任务以错误结束并返回该错误（成功类型携带像素字节、不实现 `Debug`，
/// 因此不能用 `expect_err`）。
fn expect_failure<T>(outcome: Result<T, AppError>, message: &str) -> AppError {
    match outcome {
        Ok(_) => panic!("{message}"),
        Err(err) => err,
    }
}

struct Fixture {
    /// 保持隔离数据目录存活直到用例结束。
    _dir: TempDir,
    ctx: AppContext,
    freeze_calls: Arc<AtomicUsize>,
}

/// 以注入的假抓屏端口启动隔离上下文（不启动剪贴板轮询与设备同步）。
fn start_fixture(frames: Vec<DisplayFrame>) -> Fixture {
    let dir = TempDir::new().unwrap();
    let freeze_calls = Arc::new(AtomicUsize::new(0));
    let ports = PlatformPorts {
        credentials: Arc::new(InMemoryCredentialStore::new()),
        legacy_probe: Arc::new(FixedLegacyProbe),
        clipboard: Arc::new(NoopClipboardPort),
        paste: Arc::new(NoopPastePort),
        hotkeys: Arc::new(NoopHotkeyPort),
        screen_capture: Arc::new(NoopScreenCapturePort),
        screenshot: Arc::new(MarkerPort {
            frames,
            freeze_calls: Arc::clone(&freeze_calls),
        }),
        permissions: Arc::new(StaticPermissionPort::default()),
    };
    let config = NativeAppConfig::preview_isolated(dir.path().to_path_buf());
    let ctx = AppBootstrap::start(config, ports).expect("隔离上下文应启动成功");
    Fixture {
        _dir: dir,
        ctx,
        freeze_calls,
    }
}

/// 预置一个模式的三个模型文件与清单缓存，使 `paddle_model_status` 判定为已安装。
fn seed_installed_models(ocr_root: &Path, mode: OcrMode) -> PathBuf {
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
    dir
}

#[test]
fn begin_returns_frames_and_second_begin_is_rejected() {
    let f = start_fixture(vec![marker_frame(PRIMARY_DISPLAY)]);
    let commands = f.ctx.commands();

    let begin = commands.begin_screenshot().recv().expect("首次冻结应成功");
    assert_eq!(begin.session_id, 1);
    assert_eq!(begin.frames.len(), 1);
    assert_eq!(begin.frames[0].display_id, PRIMARY_DISPLAY);
    assert_eq!(
        begin.frames[0].immutable_pixels.len(),
        (FRAME_WIDTH * FRAME_HEIGHT * 4) as usize
    );

    let err = expect_failure(
        commands.begin_screenshot().recv(),
        "同一时刻只允许一个截图会话",
    );
    assert_eq!(err.code(), "screenshot_capture");
    let message = err.to_string();
    assert!(
        message.starts_with("concurrent_session_active: "),
        "文案应以稳定令牌开头：{message}"
    );
    assert!(
        message.contains("已有进行中的截图会话"),
        "意外错误：{message}"
    );
    assert_eq!(
        f.freeze_calls.load(Ordering::SeqCst),
        1,
        "会话冲突时不得再次抓屏"
    );

    assert!(
        commands.cancel_screenshot(begin.session_id),
        "取消现有会话应返回 true"
    );
}

#[test]
fn crop_returns_frozen_marker_pixels_and_releases_session() {
    let f = start_fixture(vec![marker_frame(PRIMARY_DISPLAY)]);
    let commands = f.ctx.commands();
    let begin = commands.begin_screenshot().recv().expect("冻结应成功");

    let crop = commands
        .crop_screenshot(begin.session_id, full_frame_selection(PRIMARY_DISPLAY))
        .recv()
        .expect("裁剪应成功");
    assert_eq!(crop.rect.width, FRAME_WIDTH);
    assert_eq!(crop.rect.height, FRAME_HEIGHT);
    assert_eq!(decode_png(&crop.png), (FRAME_WIDTH, FRAME_HEIGHT, MARKER));

    let err = expect_failure(
        commands
            .crop_screenshot(begin.session_id, full_frame_selection(PRIMARY_DISPLAY))
            .recv(),
        "裁剪成功后会话必须已释放",
    );
    assert_eq!(err.code(), "screenshot_capture");
    let message = err.to_string();
    assert!(
        message.starts_with("session_not_found: "),
        "文案应以稳定令牌开头：{message}"
    );
    assert!(message.contains("截图会话不存在"), "意外错误：{message}");
}

#[test]
fn crop_after_frame_disappearance_fails_closed() {
    let f = start_fixture(vec![marker_frame(PRIMARY_DISPLAY)]);
    let commands = f.ctx.commands();
    let begin = commands.begin_screenshot().recv().expect("冻结应成功");

    let err = expect_failure(
        commands
            .crop_screenshot(begin.session_id, full_frame_selection("removed-display"))
            .recv(),
        "选区指向不存在的显示器必须失败",
    );
    assert_eq!(err.code(), "screenshot_capture");
    let message = err.to_string();
    assert!(
        message.starts_with("display_topology_changed: "),
        "文案应以稳定令牌开头：{message}"
    );
    assert!(message.contains("显示器拓扑已变化"), "意外错误：{message}");

    // 失败的裁剪不释放会话：换回仍存在的显示器可以重试
    let retry = commands
        .crop_screenshot(begin.session_id, full_frame_selection(PRIMARY_DISPLAY))
        .recv()
        .expect("失败的裁剪不应释放会话");
    assert_eq!(decode_png(&retry.png).2, MARKER);
}

#[test]
fn cancel_releases_session() {
    let f = start_fixture(vec![marker_frame(PRIMARY_DISPLAY)]);
    let commands = f.ctx.commands();
    let begin = commands.begin_screenshot().recv().expect("冻结应成功");

    assert!(commands.cancel_screenshot(begin.session_id));

    let err = expect_failure(
        commands
            .crop_screenshot(begin.session_id, full_frame_selection(PRIMARY_DISPLAY))
            .recv(),
        "取消后会话必须已释放",
    );
    assert_eq!(err.code(), "screenshot_capture");
    let message = err.to_string();
    assert!(
        message.starts_with("session_not_found: "),
        "文案应以稳定令牌开头：{message}"
    );
    assert!(message.contains("截图会话不存在"), "意外错误：{message}");
    assert!(
        !commands.cancel_screenshot(begin.session_id),
        "会话已释放后再次取消应返回 false"
    );

    let again = commands
        .begin_screenshot()
        .recv()
        .expect("取消后应能重新冻结");
    assert!(again.session_id > begin.session_id, "会话 id 必须递增");
    assert_eq!(f.freeze_calls.load(Ordering::SeqCst), 2);
    assert!(commands.cancel_screenshot(again.session_id));
}

/// 不知道会话 id 时也能释放活动会话（孤儿会话找回）。
#[test]
fn cancel_active_screenshot_releases_orphaned_session() {
    let f = start_fixture(vec![marker_frame(PRIMARY_DISPLAY)]);
    let commands = f.ctx.commands();
    assert!(
        !commands.cancel_active_screenshot(),
        "没有活动会话时应返回 false"
    );

    // 模拟孤儿会话：begin 任务完成但结果未被等待，会话 id 无从得知
    let orphan = commands.begin_screenshot();
    orphan.recv().expect("冻结应成功");
    let err = expect_failure(commands.begin_screenshot().recv(), "孤儿会话应阻止新会话");
    assert_eq!(err.code(), "screenshot_capture");
    assert!(err.to_string().starts_with("concurrent_session_active: "));

    assert!(commands.cancel_active_screenshot(), "孤儿会话应被释放");
    assert!(!commands.cancel_active_screenshot(), "释放后应返回 false");

    let again = commands
        .begin_screenshot()
        .recv()
        .expect("释放孤儿会话后应能重新冻结");
    assert!(commands.cancel_active_screenshot());
    assert!(!commands.cancel_screenshot(again.session_id));
}

#[test]
fn capture_error_tokens_cover_unsupported_platform_and_unknown_session() {
    assert_eq!(
        ipaste_gpui::ocr_runtime::capture_error_reason(&CaptureError::UnsupportedPlatform),
        "unsupported_platform"
    );
    assert_eq!(
        ipaste_gpui::ocr_runtime::capture_error_reason(&CaptureError::SessionNotFound(42)),
        "session_not_found"
    );
}

#[cfg(target_os = "windows")]
#[test]
fn recognize_without_models_reports_model_not_installed() {
    let f = start_fixture(Vec::new());

    let result: OcrResult = f
        .ctx
        .commands()
        .recognize_ocr(
            7,
            marker_png(),
            OcrMode::Fast,
            OcrEngineId::Local,
            OcrLanguage::Auto,
        )
        .recv()
        .expect("识别永远返回 OcrResult，不返回 Err");
    assert_eq!(result.generation, 7, "generation 必须原样带回");
    assert_eq!(result.error, Some(OcrError::ModelNotInstalled));
    assert!(result.text.is_empty());
    assert!(result.words.is_empty());
}

#[test]
fn recognize_with_manga_reports_unsupported() {
    let f = start_fixture(Vec::new());

    // OpenAI 兼容引擎已接线（见下方 cloud_engine_* 用例）；Manga-OCR 仍未接入。
    let result = f
        .ctx
        .commands()
        .recognize_ocr(
            9,
            marker_png(),
            OcrMode::Fast,
            OcrEngineId::Manga,
            OcrLanguage::Auto,
        )
        .recv()
        .expect("识别永远返回 OcrResult，不返回 Err");
    assert_eq!(
        result.error,
        Some(OcrError::UnsupportedEngine("manga".to_string())),
        "Manga 未接线应报不支持"
    );
    assert_eq!(result.generation, 9);
    assert!(result.text.is_empty());
    assert!(result.words.is_empty());
}

#[test]
fn insert_image_clip_stores_a_clip_with_dimensions_preview() {
    let f = start_fixture(Vec::new());
    let commands = f.ctx.commands();
    let events = f.ctx.subscribe();

    let png = marker_png();
    let clip = commands
        .insert_image_clip(png.clone(), FRAME_WIDTH, FRAME_HEIGHT)
        .recv()
        .expect("图片片段应写入历史");
    assert_eq!(clip.clip_type, "image");
    assert_eq!(clip.preview_text, "64 x 32");
    assert_eq!(clip.content_hash, hash_bytes(&png));

    let stored = commands
        .get_item(clip.id.clone(), CollectionKind::History)
        .recv()
        .expect("读取片段应成功")
        .expect("片段应可读回");
    assert_eq!(stored.preview_text, "64 x 32");

    let mut captured = Vec::new();
    for event in events.drain() {
        if let AppEvent::ClipboardCaptured { clip, total_count } = event {
            captured.push((clip.id, total_count));
        }
    }
    assert_eq!(captured, vec![(clip.id.clone(), 1)]);

    // 相同内容按哈希去重：不重复入库，也不再发布捕获事件
    let again = commands
        .insert_image_clip(png, FRAME_WIDTH, FRAME_HEIGHT)
        .recv()
        .expect("重复插入应返回既有片段");
    assert_eq!(again.id, clip.id);
    assert!(
        !events
            .drain()
            .iter()
            .any(|event| matches!(event, AppEvent::ClipboardCaptured { .. })),
        "去重命中不应再次发布 ClipboardCaptured"
    );
}

#[test]
fn remove_models_clears_directory_and_status() {
    let f = start_fixture(Vec::new());
    let commands = f.ctx.commands();
    let mode_dir = seed_installed_models(&f.ctx.paths().ocr_dir, OcrMode::Fast);

    let before = commands
        .ocr_model_status(OcrMode::Fast)
        .recv()
        .expect("查询模型状态应成功");
    assert!(before.installed, "预置模型后状态应为已安装");
    assert!(before.missing_files.is_empty());
    assert!(before.total_bytes > 0);

    commands
        .remove_ocr_models(OcrMode::Fast)
        .recv()
        .expect("删除模型应成功");
    assert!(!mode_dir.exists(), "删除后模式目录不应保留");

    let after = commands
        .ocr_model_status(OcrMode::Fast)
        .recv()
        .expect("查询模型状态应成功");
    assert!(!after.installed, "删除后状态应为未安装");
    assert_eq!(after.total_bytes, 0);
    assert!(after.missing_files.is_empty());

    commands
        .remove_ocr_models(OcrMode::Fast)
        .recv()
        .expect("目录已不存在时删除应视为成功");
}

/// Task 9：`recognize_ocr_cancellable` 必须把取消标志原样交给引擎。
/// 预置已安装的模型（否则引擎先报未安装），预置的取消标志应让结果为 `Cancelled`。
#[test]
fn recognize_ocr_cancellable_passes_cancel_flag_to_engine() {
    use std::sync::atomic::AtomicBool;

    let f = start_fixture(vec![marker_frame(PRIMARY_DISPLAY)]);
    let commands = f.ctx.commands();
    let ocr_root = f.ctx.paths().ocr_dir.clone();
    seed_installed_models(&ocr_root, OcrMode::Fast);

    let cancelled = Arc::new(AtomicBool::new(true));
    let result = f
        .ctx
        .commands()
        .recognize_ocr_cancellable(
            7,
            marker_png(),
            OcrMode::Fast,
            OcrEngineId::Local,
            OcrLanguage::Auto,
            Arc::clone(&cancelled),
        )
        .recv()
        .expect("识别任务不应返回 Err");
    assert_eq!(result.generation, 7);
    assert!(
        matches!(result.error, Some(OcrError::Cancelled)),
        "预置取消标志应得到 Cancelled，实际：{:?}",
        result.error
    );

    // 对照：未置位的标志不应被误判为取消（无模型时为未安装，有模型时为其他结果）
    let result = commands
        .recognize_ocr_cancellable(
            8,
            marker_png(),
            OcrMode::Fast,
            OcrEngineId::Local,
            OcrLanguage::Auto,
            Arc::new(AtomicBool::new(false)),
        )
        .recv()
        .expect("识别任务不应返回 Err");
    assert_eq!(result.generation, 8);
    assert!(
        !matches!(result.error, Some(OcrError::Cancelled)),
        "未取消的识别不应返回 Cancelled：{:?}",
        result.error
    );
}

// —— OpenAI 兼容引擎 ——

/// 启动一个只响应一次的本地 HTTP 模拟服务器，返回它的地址与收到的请求数。
/// 服务器等对端关闭后再释放套接字（Windows 回环上同时关闭会随机重置连接）。
fn spawn_cloud_server(
    status: u16,
    body: &'static str,
) -> (String, Arc<AtomicUsize>, Arc<std::sync::Mutex<Vec<String>>>) {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let captured = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (hits_c, captured_c) = (Arc::clone(&hits), Arc::clone(&captured));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            while let Ok(n) = stream.read(&mut tmp) {
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&buf[..pos]).to_string();
                    let len: usize = headers
                        .lines()
                        .find_map(|l| {
                            l.split_once(':')
                                .filter(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                                .map(|(_, v)| v.trim().parse().unwrap_or(0))
                        })
                        .unwrap_or(0);
                    if buf.len() >= pos + 4 + len {
                        break;
                    }
                }
            }
            hits_c.fetch_add(1, Ordering::SeqCst);
            captured_c
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(&buf).to_string());
            let resp = format!(
                "HTTP/1.1 {status} Mock\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
            // 等到客户端关闭后再释放连接：Windows 回环上若服务端在客户端关闭的同一瞬间
            // 关闭套接字，连接会被随机重置，客户端收不到响应（详见 openai.rs 的模拟服务器）。
            let mut sink = [0u8; 1024];
            while let Ok(n) = stream.read(&mut sink) {
                if n == 0 {
                    break;
                }
            }
        }
    });
    (format!("http://{addr}"), hits, captured)
}

/// 在隔离凭据库里写入一个可用的 OpenAI 兼容接口配置。
fn configure_cloud_profile(ctx: &AppContext, base_url: String) {
    use ipaste_core::model::{CloudOcrPromptMessage, OpenaiOcrProfile};
    ctx.commands()
        .save_openai_ocr_profile(
            OpenaiOcrProfile {
                // id 留空表示新建接口；传不存在的 id 会被当作「更新失败」而拒绝
                id: String::new(),
                name: "Test".to_string(),
                base_url,
                model: "vision-test".to_string(),
                api_key: "sk-test-secret".to_string(),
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

#[test]
fn cloud_engine_without_profiles_reports_unconfigured_not_unsupported() {
    let f = start_fixture(Vec::new());
    let result = f
        .ctx
        .commands()
        .recognize_ocr(
            5,
            marker_png(),
            OcrMode::Fast,
            OcrEngineId::Openai,
            OcrLanguage::Auto,
        )
        .recv()
        .expect("识别永远返回 OcrResult");
    assert_eq!(result.generation, 5);
    let err = result.error.expect("未配置接口应报错");
    assert!(
        matches!(err, OcrError::UnsupportedEngine(_)),
        "未配置应报不支持该引擎（未配置接口），实际：{err:?}"
    );
    assert_ne!(err, OcrError::UnsupportedEngine("openai".to_string()));
}

#[test]
fn cloud_engine_sends_image_to_configured_endpoint_and_returns_text() {
    let (base_url, hits, captured) = spawn_cloud_server(
        200,
        r#"{"choices":[{"message":{"content":"cloud text 42"}}]}"#,
    );
    let f = start_fixture(Vec::new());
    configure_cloud_profile(&f.ctx, base_url);

    let result = f
        .ctx
        .commands()
        .recognize_ocr(
            11,
            marker_png(),
            OcrMode::Fast,
            OcrEngineId::Openai,
            OcrLanguage::En,
        )
        .recv()
        .expect("识别永远返回 OcrResult");

    assert_eq!(result.generation, 11);
    assert_eq!(result.engine_id, OcrEngineId::Openai);
    assert!(
        result.error.is_none(),
        "已配置接口应识别成功，实际错误：{:?}",
        result.error
    );
    assert_eq!(result.text.trim(), "cloud text 42");
    assert_eq!(hits.load(Ordering::SeqCst), 1, "应恰好请求一次");
    let captured = captured.lock().unwrap();
    let request = captured.first().expect("应捕获到请求");
    assert!(
        request.contains("/chat/completions"),
        "应调用 chat/completions"
    );
    assert!(
        request.contains("data:image/png;base64,"),
        "应内联发送选区图片"
    );
    assert!(
        request.contains("Bearer sk-test-secret"),
        "应携带已保存的密钥"
    );
    assert!(request.contains("vision-test"), "应使用已保存的模型名");
}

#[test]
fn cloud_engine_reports_auth_failure_without_fallback() {
    let (base_url, hits, _captured) = spawn_cloud_server(401, r#"{"error":"bad key"}"#);
    let f = start_fixture(Vec::new());
    configure_cloud_profile(&f.ctx, base_url);

    let result = f
        .ctx
        .commands()
        .recognize_ocr(
            3,
            marker_png(),
            OcrMode::Fast,
            OcrEngineId::Openai,
            OcrLanguage::Auto,
        )
        .recv()
        .expect("识别永远返回 OcrResult");

    assert_eq!(result.error, Some(OcrError::AuthError(401)));
    assert_eq!(hits.load(Ordering::SeqCst), 1, "401 不得重试其他接口");
}

#[test]
fn cloud_engine_cancelled_before_start_makes_no_request() {
    let (base_url, hits, _captured) = spawn_cloud_server(200, "{}");
    let f = start_fixture(Vec::new());
    configure_cloud_profile(&f.ctx, base_url);

    let result = f
        .ctx
        .commands()
        .recognize_ocr_cancellable(
            1,
            marker_png(),
            OcrMode::Fast,
            OcrEngineId::Openai,
            OcrLanguage::Auto,
            Arc::new(std::sync::atomic::AtomicBool::new(true)),
        )
        .recv()
        .expect("识别永远返回 OcrResult");

    assert_eq!(result.error, Some(OcrError::Cancelled));
    assert_eq!(hits.load(Ordering::SeqCst), 0, "已取消的识别不得发出请求");
}

/// 云端接口长时间不响应时，其他命令不得被拖住：云端请求运行在独立线程上，
/// 不占用核心 worker（唯一的后台命令线程）。
#[test]
fn stalled_cloud_endpoint_does_not_block_other_commands() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    // 只接收请求但永不回复的服务器
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut buf = [0u8; 1024];
            // 持有连接直到对端关闭（客户端 60 秒超时前一直阻塞）
            while let Ok(n) = stream.read(&mut buf) {
                if n == 0 {
                    break;
                }
            }
            let _ = stream.flush();
        }
    });

    let f = start_fixture(Vec::new());
    configure_cloud_profile(&f.ctx, base_url);
    let commands = f.ctx.commands();

    // 发起云端识别（会一直等服务器回复），但不等待它的结果
    let _pending = commands.recognize_ocr(
        21,
        marker_png(),
        OcrMode::Fast,
        OcrEngineId::Openai,
        OcrLanguage::Auto,
    );

    // 与此同时，走核心 worker 的普通命令必须很快返回
    let started = std::time::Instant::now();
    let snapshot = commands
        .snapshot()
        .recv()
        .expect("核心 worker 上的命令应正常完成");
    let elapsed = started.elapsed();
    assert!(
        elapsed < std::time::Duration::from_secs(5),
        "云端接口卡住时其他命令被拖住了 {elapsed:?}"
    );
    assert!(snapshot.page.clips.is_empty() || !snapshot.page.clips.is_empty());
}
