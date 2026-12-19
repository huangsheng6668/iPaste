//! Primary UI GPUI 窗口级集成测试（在 TestAppContext 上验证主面板、查看器与设置窗口渲染与状态契约）。

use gpui::TestAppContext;
use ipaste_core::model::{ClipItem, ClipPage, CollectionKind, PanelLayout};
use ipaste_gpui::main_panel_state::PanelEvent;
use ipaste_gpui::ocr_state::OcrUiEvent;
use ipaste_gpui::viewer_state::{ViewerEvent, ViewerHandoff};
use ipaste_gpui::windows::clip_viewer::ClipViewerWindow;
use ipaste_gpui::windows::main_panel::MainPanelWindow;
use ipaste_gpui::windows::ocr_overlay::OcrOverlayWindow;
use ipaste_gpui::windows::ocr_result::OcrResultWindow;
use ipaste_gpui::windows::settings::{SettingsSection, SettingsWindow};
use ipaste_ocr::types::{OcrEngineId, OcrLanguage, OcrResult, OcrWord};
use ipaste_platform::capture::PhysicalRect;

#[gpui::test]
fn main_panel_virtualizes_large_page_and_switches_layout_geometry(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(|window, cx| MainPanelWindow::new(None, window, cx));

    let clips: Vec<ClipItem> = (0..500)
        .map(|i| ClipItem {
            id: format!("clip-{i}"),
            clip_type: "text".into(),
            content_hash: format!("hash-{i}"),
            display_name: None,
            preview_text: format!("Synthetic item {i}"),
            text: format!("Synthetic item {i}"),
            source_app: None,
            last_captured_at: "2026-12-20T00:00:00Z".into(),
            favorite_count: 0,
            is_pinned: false,
        })
        .collect();

    cx.update(|_window, cx| {
        view.update(cx, |panel, cx| {
            panel.dispatch(
                PanelEvent::HistoryPageLoaded {
                    request_id: 0,
                    page: ClipPage {
                        clips,
                        has_more: true,
                        total_count: 500,
                        all_count: 500,
                        text_count: 500,
                        image_count: 0,
                    },
                    append: false,
                },
                cx,
            );
        });
    });
    cx.run_until_parked();

    let rendered = cx.read(|app| view.read(app).last_rendered_row_count);
    assert!(
        rendered > 0 && rendered < 40,
        "500 条记录的虚拟列表单帧不应构造全部离屏行，实际构造 {rendered} 行"
    );

    // 验证 560×620 与 720×620 布局尺寸切换
    assert_eq!(
        cx.read(|app| view.read(app).target_window_size()),
        (560.0, 620.0)
    );
    cx.update(|_window, cx| {
        view.update(cx, |panel, cx| {
            panel.layout = PanelLayout::Side;
            cx.notify();
        });
    });
    cx.run_until_parked();
    assert_eq!(
        cx.read(|app| view.read(app).target_window_size()),
        (720.0, 620.0)
    );
}

#[gpui::test]
fn clip_viewer_and_settings_windows_render_cleanly(cx: &mut TestAppContext) {
    let (viewer, vcx) = cx.add_window_view(ClipViewerWindow::new);
    vcx.update(|_window, cx| {
        viewer.update(cx, |v, cx| {
            v.dispatch(
                ViewerEvent::Open(ViewerHandoff {
                    item_id: "clip-1".into(),
                    collection: CollectionKind::History,
                    original_history_id: Some("clip-1".into()),
                    request_id: 1,
                }),
                cx,
            );
            v.dispatch(
                ViewerEvent::ItemLoaded {
                    request_id: 1,
                    result: Ok(Some(ClipItem {
                        id: "clip-1".into(),
                        clip_type: "text".into(),
                        content_hash: "h1".into(),
                        display_name: Some("Note".into()),
                        preview_text: "hello".into(),
                        text: "hello viewer".into(),
                        source_app: None,
                        last_captured_at: "2026-12-20T00:00:00Z".into(),
                        favorite_count: 0,
                        is_pinned: false,
                    })),
                },
                cx,
            );
        });
    });
    vcx.run_until_parked();
    assert_eq!(
        vcx.read(|app| viewer.read(app).state.draft_text.clone()),
        "hello viewer"
    );

    let (settings, scx) = cx.add_window_view(SettingsWindow::new);
    for section in [
        SettingsSection::General,
        SettingsSection::Shortcuts,
        SettingsSection::Data,
        SettingsSection::Permissions,
        SettingsSection::Ocr,
        SettingsSection::About,
    ] {
        scx.update(|_window, cx| {
            settings.update(cx, |s, cx| s.select_section(section, cx));
        });
        scx.run_until_parked();
    }
}

#[gpui::test]
fn ocr_overlay_and_result_windows_render_cleanly(cx: &mut TestAppContext) {
    let (overlay, ocx) = cx
        .add_window_view(|window, cx| OcrOverlayWindow::new("display-primary".into(), window, cx));
    ocx.update(|_window, cx| {
        overlay.update(cx, |o, cx| {
            o.update_selection(
                Some(PhysicalRect {
                    x: 10,
                    y: 20,
                    width: 240,
                    height: 120,
                }),
                cx,
            );
        });
    });
    ocx.run_until_parked();
    assert!(ocx.read(|app| overlay.read(app).selection.is_some()));

    ocx.update(|_window, cx| {
        overlay.update(cx, |o, cx| o.cancel(cx));
    });
    ocx.run_until_parked();
    assert!(ocx.read(|app| overlay.read(app).cancelled));

    let (ocr_win, rcx) = cx.add_window_view(OcrResultWindow::new);
    rcx.update(|_window, cx| {
        ocr_win.update(cx, |w, cx| {
            w.dispatch(
                OcrUiEvent::OpenForImage {
                    item_id: "shot-1".into(),
                },
                cx,
            );
            let gen = w.state.generation;
            w.dispatch(
                OcrUiEvent::RecognitionCompleted(OcrResult {
                    generation: gen,
                    text: "Hello GPUI OCR".into(),
                    detected_languages: vec!["en".into()],
                    engine_id: OcrEngineId::Local,
                    words: vec![OcrWord {
                        text: "Hello".into(),
                        left: 0.1,
                        top: 0.1,
                        width: 0.2,
                        height: 0.1,
                        confidence: 99.0,
                        line_index: 0,
                        word_index: 0,
                    }],
                    error: None,
                }),
                cx,
            );
            w.dispatch(OcrUiEvent::SelectLanguage(OcrLanguage::Ja), cx);
            w.dispatch(OcrUiEvent::ToggleCollapse, cx);
        });
    });
    rcx.run_until_parked();
    assert!(rcx.read(|app| ocr_win.read(app).state.collapsed));
}
