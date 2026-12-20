//! Primary UI GPUI 窗口级集成测试（在 TestAppContext 上验证主面板、查看器与设置窗口渲染与状态契约）。

use gpui::TestAppContext;
use ipaste_core::model::{AutoSyncMode, ClipItem, ClipPage, CollectionKind, PanelLayout};
use ipaste_gpui::main_panel_state::PanelEvent;
use ipaste_gpui::ocr_state::OcrUiEvent;
use ipaste_gpui::updater::{UpdateDialogEvent, UpdateDialogPhase};
use ipaste_gpui::viewer_state::{ViewerEvent, ViewerHandoff};
use ipaste_gpui::windows::clip_viewer::ClipViewerWindow;
use ipaste_gpui::windows::lan_sync::LanSyncWindow;
use ipaste_gpui::windows::main_panel::MainPanelWindow;
use ipaste_gpui::windows::ocr_overlay::OcrOverlayWindow;
use ipaste_gpui::windows::ocr_result::OcrResultWindow;
use ipaste_gpui::windows::settings::{SettingsSection, SettingsWindow};
use ipaste_gpui::windows::update_dialog::UpdateDialogWindow;
use ipaste_ocr::types::{OcrEngineId, OcrLanguage, OcrResult, OcrWord};
use ipaste_platform::capture::PhysicalRect;
use ipaste_sync::lan::service::{LanDeviceView, PendingApproval};
use ipaste_updater::service::UpdaterState;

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
        SettingsSection::CloudSync,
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

#[gpui::test]
fn pair_approval_event_reaches_ui_under_event_flood(cx: &mut TestAppContext) {
    let (lan_win, lcx) = cx.add_window_view(LanSyncWindow::new);
    lcx.update(|_window, cx| {
        lan_win.update(cx, |w, cx| {
            w.devices.push(LanDeviceView {
                node_id: "node-peer-1".into(),
                device_name: "MacBook Pro".into(),
                send_mode: AutoSyncMode::TextOnly,
                recv_mode: AutoSyncMode::TextOnly,
                revoked: false,
            });
            w.record_status_flood(200, cx);
            w.push_pair_approval(
                PendingApproval {
                    peer_id: "node-new-peer".into(),
                    device_name: "Workstation".into(),
                },
                cx,
            );
            w.record_status_flood(500, cx);
        });
    });
    lcx.run_until_parked();

    assert_eq!(
        lcx.read(|app| lan_win.read(app).pending_approvals.len()),
        1,
        "高频状态事件洪峰下绝不能丢弃配对审批请求"
    );

    lcx.update(|_window, cx| {
        lan_win.update(cx, |w, cx| {
            assert!(w.update_device_modes("node-peer-1", AutoSyncMode::All, AutoSyncMode::Off, cx));
            assert!(w.revoke_device("node-peer-1", cx));
        });
    });
    lcx.run_until_parked();

    let dev = lcx.read(|app| lan_win.read(app).devices[0].clone());
    assert_eq!(dev.send_mode, AutoSyncMode::All);
    assert_eq!(dev.recv_mode, AutoSyncMode::Off);
    assert!(dev.revoked);
}

#[gpui::test]
fn about_settings_renders_all_updater_states(cx: &mut TestAppContext) {
    let (settings, scx) = cx.add_window_view(SettingsWindow::new);
    scx.update(|_window, cx| {
        settings.update(cx, |s, cx| s.select_section(SettingsSection::About, cx));
    });

    let states = [
        UpdaterState::Idle,
        UpdaterState::Checking,
        UpdaterState::UpToDate {
            current_version: "1.12.1".into(),
        },
        UpdaterState::Available {
            version: "1.13.0".into(),
            notes: Some("Native GPUI".into()),
        },
        UpdaterState::Downloading {
            version: "1.13.0".into(),
            downloaded_bytes: 512,
            total_bytes: Some(1024),
        },
        UpdaterState::Verifying {
            version: "1.13.0".into(),
        },
        UpdaterState::Installing {
            version: "1.13.0".into(),
        },
        UpdaterState::ReadyToInstall {
            version: "1.13.0".into(),
        },
        UpdaterState::RestartPending {
            version: "1.13.0".into(),
        },
        UpdaterState::Error {
            message: "signature mismatch".into(),
        },
    ];

    for state in states {
        scx.update(|_window, cx| {
            settings.update(cx, |s, cx| s.set_updater_state(state.clone(), cx));
        });
        scx.run_until_parked();
    }
}

#[gpui::test]
fn update_dialog_reopen_does_not_duplicate_install_and_renders_all_states(cx: &mut TestAppContext) {
    let (dlg, dcx) = cx.add_window_view(UpdateDialogWindow::new);
    dcx.update(|_window, cx| {
        dlg.update(cx, |w, cx| {
            let eff = w.dispatch(UpdateDialogEvent::StartCheck, cx);
            assert_eq!(eff.len(), 1);
            w.dispatch(
                UpdateDialogEvent::UpdateAvailable {
                    version: "1.13.0".into(),
                    notes: Some("Verified GPUI candidate".into()),
                },
                cx,
            );
            let first = w.dispatch(UpdateDialogEvent::RequestInstall, cx);
            assert_eq!(first.len(), 1);
            let gen = w.state.generation;
            w.dispatch(UpdateDialogEvent::CloseOrHide, cx);
            w.dispatch(UpdateDialogEvent::Open, cx);
            let dup = w.dispatch(UpdateDialogEvent::RequestInstall, cx);
            assert!(dup.is_empty(), "关闭并重开更新窗口绝不能重复触发安装");
            w.dispatch(
                UpdateDialogEvent::DownloadProgress {
                    generation: gen,
                    version: "1.13.0".into(),
                    downloaded_bytes: 512,
                    total_bytes: Some(1024),
                },
                cx,
            );
            w.dispatch(
                UpdateDialogEvent::BeginVerifying {
                    generation: gen,
                    version: "1.13.0".into(),
                },
                cx,
            );
            w.dispatch(
                UpdateDialogEvent::BeginInstalling {
                    generation: gen,
                    version: "1.13.0".into(),
                },
                cx,
            );
            w.dispatch(
                UpdateDialogEvent::RestartRequired {
                    generation: gen,
                    version: "1.13.0".into(),
                },
                cx,
            );
        });
    });
    dcx.run_until_parked();
    assert_eq!(
        dcx.read(|app| dlg.read(app).state.phase.clone()),
        UpdateDialogPhase::RestartPending {
            version: "1.13.0".into()
        }
    );
}
