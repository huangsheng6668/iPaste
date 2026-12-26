//! 真实推理冒烟测试：从线上清单下载真实 Paddle 模型到临时目录，跑完整链路
//! （下载 → 校验 → 安装 → 加载引擎 → 识别 → 结果映射）。
//! 需要网络与模型文件，因此全部 `#[ignore]`，只在 Windows 编译：
//! `cargo test --locked -p ipaste-ocr --test paddle_smoke -- --ignored --nocapture`

#![cfg(target_os = "windows")]

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ipaste_core::model::OcrMode;
use ipaste_ocr::dispatch::OcrEnginePort;
use ipaste_ocr::engine::paddle::PaddleEngine;
use ipaste_ocr::installer::source::{
    install_paddle_models, manifest_sources, paddle_model_status, HttpFetcher,
};
use ipaste_ocr::types::{OcrEngineId, OcrError, OcrLanguage, OcrRequest, OcrResult, OcrSource};

const FIXTURE_WIDTH: f64 = 900.0;
const FIXTURE_HEIGHT: f64 = 300.0;

fn fixture_png_bytes() -> Vec<u8> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("paddle-sample.png");
    std::fs::read(&path).unwrap_or_else(|error| panic!("读取夹具图失败：{error}"))
}

fn fixture_request() -> OcrRequest {
    OcrRequest {
        generation: 7,
        source: OcrSource::OwnedImageBytes {
            bytes: fixture_png_bytes(),
            mime: "image/png".to_string(),
        },
        engine: OcrEngineId::Local,
        language: OcrLanguage::Auto,
    }
}

fn install_models(root: &Path, mode: OcrMode) -> Duration {
    let started = Instant::now();
    let http = HttpFetcher::new(
        Duration::from_secs(10),
        Duration::from_secs(120),
        Arc::new(|_done, _total| {}),
    )
    .expect("构建下载器");
    let sources = manifest_sources(&[], mode);
    install_paddle_models(
        root,
        mode,
        &sources,
        &|url| http.fetch_manifest(url, mode),
        &http,
    )
    .unwrap_or_else(|error| panic!("安装 {mode:?} 模型失败：{error}"));
    let elapsed = started.elapsed();
    assert!(
        paddle_model_status(root, mode).installed,
        "{mode:?} 模型安装后状态应为已安装"
    );
    elapsed
}

fn recognize(root: &Path, mode: OcrMode) -> (OcrResult, Duration) {
    let engine = PaddleEngine::new(root.to_path_buf(), mode);
    let started = Instant::now();
    let result = engine
        .recognize(&fixture_request(), &AtomicBool::new(false))
        .unwrap_or_else(|error| panic!("{mode:?} 识别失败：{error}"));
    (result, started.elapsed())
}

fn assert_recognizes_fixture(result: &OcrResult, mode: OcrMode) {
    assert_eq!(result.error, None, "{mode:?} 不应返回错误");
    assert_eq!(result.generation, 7);
    assert_eq!(result.engine_id, OcrEngineId::Local);
    assert_eq!(result.detected_languages, vec!["zh-Hans+en".to_string()]);
    assert!(
        result.text.contains("iPaste") && result.text.contains("12345"),
        "{mode:?} 英文行识别错误：{:?}",
        result.text
    );
    assert!(
        result.text.contains("剪贴板"),
        "{mode:?} 中文行识别错误：{:?}",
        result.text
    );
    assert!(!result.words.is_empty(), "{mode:?} 应返回分词结果");
    for word in &result.words {
        assert!(
            word.left >= 0.0
                && word.top >= 0.0
                && word.left + word.width <= FIXTURE_WIDTH + 1.0
                && word.top + word.height <= FIXTURE_HEIGHT + 20.0,
            "{mode:?} 分词框越界：{:?}",
            word
        );
        assert!(
            word.line_index >= 0 && word.word_index >= 0,
            "{mode:?} 分词索引无效：{:?}",
            word
        );
    }
}

#[test]
#[ignore]
fn paddle_engine_recognizes_rendered_text() {
    let root = tempfile::tempdir().unwrap();
    let install_time = install_models(root.path(), OcrMode::Fast);

    let (result, recognize_time) = recognize(root.path(), OcrMode::Fast);
    println!("fast recognised text: {:?}", result.text);
    println!(
        "fast words: {} (install {:?}, recognize {:?})",
        result.words.len(),
        install_time,
        recognize_time
    );
    for word in &result.words {
        println!(
            "fast word line={} idx={} box=({:.1}, {:.1}, {:.1}x{:.1}) conf={:.3} text={:?}",
            word.line_index,
            word.word_index,
            word.left,
            word.top,
            word.width,
            word.height,
            word.confidence,
            word.text
        );
    }
    assert_recognizes_fixture(&result, OcrMode::Fast);
}

#[test]
#[ignore]
fn cancelled_recognition_returns_cancelled() {
    let root = tempfile::tempdir().unwrap();
    install_models(root.path(), OcrMode::Fast);

    let engine = PaddleEngine::new(root.path().to_path_buf(), OcrMode::Fast);
    let error = engine
        .recognize(&fixture_request(), &AtomicBool::new(true))
        .expect_err("已取消的请求应返回错误");
    assert_eq!(error, OcrError::Cancelled);
}

#[test]
#[ignore]
fn best_mode_models_install_and_recognize() {
    let root = tempfile::tempdir().unwrap();
    let install_time = install_models(root.path(), OcrMode::Best);

    let (result, recognize_time) = recognize(root.path(), OcrMode::Best);
    println!("best recognised text: {:?}", result.text);
    println!(
        "best words: {} (install {:?}, recognize {:?})",
        result.words.len(),
        install_time,
        recognize_time
    );
    for word in &result.words {
        println!(
            "best word line={} idx={} box=({:.1}, {:.1}, {:.1}x{:.1}) conf={:.3} text={:?}",
            word.line_index,
            word.word_index,
            word.left,
            word.top,
            word.width,
            word.height,
            word.confidence,
            word.text
        );
    }
    assert_recognizes_fixture(&result, OcrMode::Best);
}
