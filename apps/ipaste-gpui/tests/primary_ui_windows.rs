//! Primary UI GPUI 窗口级集成测试（在 TestAppContext 上验证主面板、查看器与设置窗口渲染与状态契约）。

#[path = "primary_ui_windows/categories.rs"]
mod categories;
#[path = "primary_ui_windows/lifecycle.rs"]
mod lifecycle;
#[path = "primary_ui_windows/models.rs"]
mod models;
#[path = "primary_ui_windows/settings_writes.rs"]
mod settings_writes;

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{point, px, size, Modifiers, MouseButton, TestAppContext};
use ipaste_core::model::OcrEngine;
use ipaste_core::model::{ClipItem, ClipPage, CollectionKind, PanelLayout};
use ipaste_gpui::main_panel_state::PanelEvent;
use ipaste_gpui::ocr_state::OcrUiEvent;
use ipaste_gpui::overlay_state::{OverlayOutcome, OverlayRect};
use ipaste_gpui::theme::{UPDATE_DIALOG_DEFAULT_HEIGHT, UPDATE_DIALOG_DEFAULT_WIDTH};
use ipaste_gpui::updater::{UpdateDialogEvent, UpdateDialogPhase};
use ipaste_gpui::viewer_state::{ViewerEvent, ViewerHandoff};
use ipaste_gpui::windows::clip_viewer::ClipViewerWindow;
use ipaste_gpui::windows::main_panel::MainPanelWindow;
use ipaste_gpui::windows::ocr_overlay::{OcrOverlayWindow, OverlayOutcomeSink};
use ipaste_gpui::windows::ocr_result::OcrResultWindow;
use ipaste_gpui::windows::settings::{SettingsSection, SettingsWindow};
use ipaste_gpui::windows::update_dialog::UpdateDialogWindow;
use ipaste_ocr::types::{OcrEngineId, OcrLanguage, OcrResult, OcrWord};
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

    for width in [420., 479., 480., 560., 720.] {
        cx.simulate_resize(size(px(width), px(480.)));
        cx.run_until_parked();
        let list = cx.debug_bounds("panel-list").expect("列表应可见");
        assert!(list.size.width >= px(160.) && list.size.height > px(0.));
        if width < 480. {
            assert!(list.size.width > px(width - 40.));
        } else {
            let inspector = cx.debug_bounds("panel-inspector").expect("检查器应可见");
            assert!(list.origin.x + list.size.width <= inspector.origin.x);
            assert!(inspector.origin.x + inspector.size.width <= px(width));
        }
    }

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
    let (overlay, ocx) =
        cx.add_window_view(|window, cx| OcrOverlayWindow::new(None, None, window, cx));
    ocx.simulate_resize(size(px(800.), px(600.)));
    ocx.run_until_parked();
    assert!(ocx.read(|app| overlay.read(app).rect().is_none()));

    // 拖拽中：选区实时规范化并绘制
    ocx.simulate_mouse_down(
        point(px(250.), px(140.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    ocx.simulate_mouse_move(
        point(px(10.), px(20.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    ocx.run_until_parked();
    assert_eq!(
        ocx.read(|app| overlay.read(app).rect()),
        Some(OverlayRect {
            left: 10.0,
            top: 20.0,
            width: 240.0,
            height: 120.0
        })
    );
    assert!(ocx
        .debug_bounds("ocr-overlay-root")
        .is_some_and(|b| f32::from(b.size.width) == 800.0 && f32::from(b.size.height) == 600.0));

    // Esc 立即取消并清空选区
    ocx.simulate_keystrokes("escape");
    ocx.run_until_parked();
    assert!(ocx.read(|app| overlay.read(app).rect().is_none()));
    assert!(ocx.read(|app| overlay.read(app).is_finished()));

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
fn about_settings_renders_all_updater_states(cx: &mut TestAppContext) {
    let (settings, scx) = cx.add_window_view(SettingsWindow::new);
    scx.update(|_window, cx| {
        settings.update(cx, |s, cx| s.select_section(SettingsSection::About, cx));
    });

    let states = [
        UpdaterState::Idle,
        UpdaterState::Checking,
        UpdaterState::UpToDate {
            current_version: "1.0.0".into(),
        },
        UpdaterState::Available {
            version: "1.0.1".into(),
            notes: Some("Native GPUI".into()),
        },
        UpdaterState::Downloading {
            version: "1.0.1".into(),
            downloaded_bytes: 512,
            total_bytes: Some(1024),
        },
        UpdaterState::Verifying {
            version: "1.0.1".into(),
        },
        UpdaterState::Installing {
            version: "1.0.1".into(),
        },
        UpdaterState::ReadyToInstall {
            version: "1.0.1".into(),
        },
        UpdaterState::RestartPending {
            version: "1.0.1".into(),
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
                    version: "1.0.1".into(),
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
                    version: "1.0.1".into(),
                    downloaded_bytes: 512,
                    total_bytes: Some(1024),
                },
                cx,
            );
            w.dispatch(
                UpdateDialogEvent::BeginVerifying {
                    generation: gen,
                    version: "1.0.1".into(),
                },
                cx,
            );
            w.dispatch(
                UpdateDialogEvent::BeginInstalling {
                    generation: gen,
                    version: "1.0.1".into(),
                },
                cx,
            );
            w.dispatch(
                UpdateDialogEvent::RestartRequired {
                    generation: gen,
                    version: "1.0.1".into(),
                },
                cx,
            );
        });
    });
    dcx.run_until_parked();
    assert_eq!(
        dcx.read(|app| dlg.read(app).state.phase.clone()),
        UpdateDialogPhase::RestartPending {
            version: "1.0.1".into()
        }
    );
}

/// 1.14.x 实际发布说明的体量（中英双语、Markdown 标题）。v1.14.3 及更早版本的更新弹窗
/// 被这样的长日志撑破：「下载并安装」按钮被挤出 380px 高的窗口，用户无法在应用内更新。
const LONG_RELEASE_NOTES: &str = "\
## 原生 GPUI 桌面架构升级 / Native GPUI desktop architecture

iPaste 已全面升级为原生 Rust + GPUI 桌面应用（零 WebView2 / 零浏览器内核开销），保留原有本地剪贴板历史数据库、分类快照、系统凭据与设置，并支持从旧版应用内无缝升级。

iPaste now runs as a native Rust + GPUI desktop app with zero WebView2 overhead. Existing local history, saved categories, credentials, and preferences are preserved across in-app upgrades.

## 设备同步兼容性 / Device sync compatibility

设备同步协议已升级到 v6，v5 与 v6 不能互连。请升级同步双方；现有设备身份、配对记录和同步偏好将保留。升级后若双方都无法重连，请用新邀请恢复连接。

Device sync uses protocol v6. v5 and v6 cannot connect to each other. Update both devices. Existing identities, pairings, and sync preferences are retained. If neither device can reconnect after updating, use a new invitation.

## macOS 首次安装提示

iPaste 的 macOS 安装包目前未经 Apple 公证，从浏览器下载后可能被 Gatekeeper 拦截并提示「已损坏，无法打开」。这不是文件损坏，可正常使用。

```bash
bash <(curl -fsSL https://github.com/huangsheng6668/iPaste/releases/latest/download/install-macos.sh)
```

## macOS 权限提示

截图识别文字需要「屏幕录制」权限（与「辅助功能」是两个不同的权限），请在 系统设置 → 隐私与安全性 中开启，并完全重启 iPaste。";

#[gpui::test]
fn update_dialog_keeps_actions_visible_with_long_release_notes(cx: &mut TestAppContext) {
    let (dlg, dcx) = cx.add_window_view(UpdateDialogWindow::new);
    dcx.simulate_resize(size(
        px(UPDATE_DIALOG_DEFAULT_WIDTH),
        px(UPDATE_DIALOG_DEFAULT_HEIGHT),
    ));
    dcx.update(|_window, cx| {
        dlg.update(cx, |w, cx| {
            w.dispatch(
                UpdateDialogEvent::UpdateAvailable {
                    version: "9.9.9".into(),
                    notes: Some(LONG_RELEASE_NOTES.to_string()),
                },
                cx,
            );
        });
    });
    dcx.run_until_parked();

    let window_height = UPDATE_DIALOG_DEFAULT_HEIGHT;
    let actions = dcx
        .debug_bounds("update-actions")
        .expect("底部操作栏应参与布局");
    let actions_bottom = f32::from(actions.origin.y + actions.size.height);
    assert!(
        actions_bottom <= window_height,
        "操作栏被长日志挤出窗口：bottom {actions_bottom} > {window_height}"
    );

    let notes = dcx
        .debug_bounds("update-notes-scroll")
        .expect("更新日志阅读区应参与布局");
    let actions_top = f32::from(actions.origin.y);
    let notes_top = f32::from(notes.origin.y);
    let notes_bottom = f32::from(notes.origin.y + notes.size.height);
    let notes_height = f32::from(notes.size.height);
    assert!(
        notes_top >= 0.0 && notes_bottom <= actions_top,
        "日志阅读区必须完整落在操作栏上方：notes {notes_top}..{notes_bottom}，actions top {actions_top}"
    );
    assert!(
        notes_height >= 120.0,
        "日志阅读区过小，无法阅读：{notes_height}"
    );
}

#[gpui::test]
fn main_panel_loads_isolated_store_and_executes_search_with_fallback(cx: &mut TestAppContext) {
    fn wait_for(
        vcx: &mut gpui::VisualTestContext,
        mut pred: impl FnMut(&mut gpui::VisualTestContext) -> bool,
    ) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            vcx.run_until_parked();
            if pred(vcx) {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for background worker to deliver GPUI state update"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    let dir = tempfile::tempdir().expect("tempdir");
    let app_ctx =
        ipaste_gpui::app::start_preview_context(dir.path().to_path_buf()).expect("preview ctx");
    let commands = app_ctx.commands();
    let seeded = commands.seed_demo_if_empty().recv().expect("seed demo");
    assert_eq!(seeded, 8);
    // 二次调用幂等不重复写入
    assert_eq!(commands.seed_demo_if_empty().recv().expect("seed again"), 0);

    let (view, vcx) =
        cx.add_window_view(|window, cx| MainPanelWindow::new(Some(commands), window, cx));
    wait_for(vcx, |vcx| {
        vcx.read(|app| view.read(app).state.page.clips.len() == 8)
    });

    assert_eq!(vcx.read(|app| view.read(app).state.page.clips.len()), 8);
    assert_eq!(vcx.read(|app| view.read(app).state.categories.len()), 2);

    // 中文检索经后台 worker 返回过滤结果
    vcx.update(|window, cx| {
        view.update(cx, |panel, cx| {
            panel.dispatch_and_run(PanelEvent::SearchTextChanged("中文".into()), window, cx);
        });
    });
    wait_for(vcx, |vcx| {
        vcx.read(|app| !view.read(app).state.loading && view.read(app).state.page.clips.len() == 1)
    });
    assert_eq!(vcx.read(|app| view.read(app).state.page.clips.len()), 1);
    let hit_id = vcx
        .read(|app| view.read(app).state.selected_id.clone())
        .expect("should select matched row");

    // 删除记录并校验 SQLite 持久化删除
    vcx.update(|window, cx| {
        view.update(cx, |panel, cx| {
            panel.dispatch_and_run(
                PanelEvent::Command(ipaste_gpui::keyboard::PanelCommand::Delete),
                window,
                cx,
            );
        });
    });
    wait_for(vcx, |vcx| {
        vcx.read(|app| view.read(app).state.visible_ids())
            .iter()
            .all(|id| id != &hit_id)
    });
    assert!(vcx
        .read(|app| view.read(app).state.visible_ids())
        .iter()
        .all(|id| id != &hit_id));

    let remaining = app_ctx
        .commands()
        .snapshot()
        .recv()
        .expect("snapshot")
        .page
        .total_count;
    assert_eq!(remaining, 7);
    app_ctx.shutdown();
}

#[test]
fn launch_options_parse_and_safe_data_dir_guard() {
    use ipaste_gpui::app::{assert_safe_isolated_data_dir, InitialWindow, LaunchOptions};
    use std::path::Path;

    let login = LaunchOptions::parse(["--background"]).unwrap();
    assert!(login.background && !login.is_isolated_preview());
    assert!(!LaunchOptions::default().background);
    let opts = LaunchOptions::parse([
        "--data-dir",
        "fixture-dir",
        "--seed-demo",
        "--popup",
        "--frameless",
        "--layout",
        "side",
        "--window",
        "settings",
    ])
    .expect("parse options");
    assert_eq!(opts.data_dir.as_deref(), Some(Path::new("fixture-dir")));
    assert!(opts.seed_demo);
    assert!(opts.popup);
    assert!(opts.frameless);
    assert_eq!(opts.layout_override, Some(PanelLayout::Side));
    assert_eq!(opts.initial_window, InitialWindow::Settings);
    assert!(!opts.bench_ready_exit);
    for flag in ["--bench-ready-exit", "--bench-offscreen"] {
        let bench = LaunchOptions::parse([flag]).unwrap();
        assert!(bench.is_isolated_preview());
        assert_eq!(bench.bench_ready_exit, flag == "--bench-ready-exit");
        assert_eq!(bench.bench_offscreen, flag == "--bench-offscreen");
        assert!(LaunchOptions::parse([flag, "--window", "settings"]).is_err());
    }
    assert!(LaunchOptions::parse(["--bench-ready-exit", "--bench-offscreen"]).is_err());
    let reopen = LaunchOptions::parse(["--bench-offscreen", "--reopen"]).unwrap();
    assert!(reopen.is_isolated_preview() && reopen.bench_reopen_count == 1);
    let interactions = [
        "--bench-offscreen",
        "--interactions",
        "--data-dir",
        "fixture-dir",
    ];
    let bench = LaunchOptions::parse(interactions).unwrap();
    assert!(bench.bench_interactions && bench.is_isolated_preview());
    assert!(LaunchOptions::parse(["--interactions"]).is_err());
    assert!(LaunchOptions::parse(["--bench-offscreen", "--interactions"]).is_err());
    for flag in ["--reopen", "--seed-demo", "--bench-ready-exit"] {
        assert!(LaunchOptions::parse(interactions.into_iter().chain([flag])).is_err());
    }
    assert!(LaunchOptions::parse(["--reuse"]).is_err());
    assert!(LaunchOptions::parse(["--bench-offscreen", "--reuse"]).is_err());
    assert!(LaunchOptions::parse(["--reuse", "--reopen"]).is_err());
    assert!(LaunchOptions::parse(interactions.into_iter().chain(["--reuse"])).is_err());
    let reuse = LaunchOptions::parse(["--bench-offscreen", "--reuse", "--reopen"]).unwrap();
    assert!(reuse.bench_reuse && reuse.is_isolated_preview());
    assert_eq!(reuse.bench_reopen_count, 1);
    let count = ["--bench-offscreen", "--reopen-count"];
    for value in ["1", "500", "2000"] {
        let opts = LaunchOptions::parse(count.into_iter().chain([value])).unwrap();
        assert!(opts.is_isolated_preview());
        assert_eq!(opts.bench_reopen_count, value.parse::<u32>().unwrap());
    }
    for value in ["0", "-1", "2001", "3.5", "x"] {
        assert!(LaunchOptions::parse(count.into_iter().chain([value])).is_err());
    }
    assert!(LaunchOptions::parse(count).is_err());
    assert!(LaunchOptions::parse(["--reopen-count", "100"]).is_err());
    for flag in ["--reopen", "--interactions"] {
        assert!(LaunchOptions::parse(count.into_iter().chain(["2", flag])).is_err());
    }
    assert!(LaunchOptions::parse(["--reopen"]).is_err());
    assert!(LaunchOptions::parse(["--bench-ready-exit", "--reopen"]).is_err());

    assert!(LaunchOptions::parse(["--unknown"]).is_err());

    assert!(assert_safe_isolated_data_dir(Path::new(
        r"C:\Users\alice\AppData\Roaming\com.ipaste.desktop"
    ))
    .is_err());
    assert!(assert_safe_isolated_data_dir(Path::new(
        r"\\?\C:\Users\alice\AppData\Roaming\com.ipaste.desktop"
    ))
    .is_err());
    assert!(assert_safe_isolated_data_dir(Path::new(
        r"C:\Temp\..\Users\alice\AppData\Roaming\com.ipaste.desktop"
    ))
    .is_err());
    assert!(assert_safe_isolated_data_dir(Path::new(
        "/Users/alice/Library/Application Support/com.ipaste.desktop"
    ))
    .is_err());

    let temp_fixture = std::env::temp_dir().join("ipaste-gpui-safe-fixture");
    assert!(assert_safe_isolated_data_dir(&temp_fixture).is_ok());
}

#[gpui::test]
fn redesigned_main_panel_renders_color_link_code_in_light_and_dark_themes(cx: &mut TestAppContext) {
    use ipaste_gpui::theme::ThemeMode;

    let (view, vcx) = cx.add_window_view(|window, cx| MainPanelWindow::new(None, window, cx));
    let items = vec![
        ClipItem {
            id: "c-color".into(),
            clip_type: "color".into(),
            content_hash: "h-color".into(),
            display_name: Some("Accent Teal".into()),
            preview_text: "#0F766E".into(),
            text: "#0F766E".into(),
            source_app: None,
            last_captured_at: "2026-12-20T00:00:00Z".into(),
            favorite_count: 0,
            is_pinned: true,
        },
        ClipItem {
            id: "c-link".into(),
            clip_type: "link".into(),
            content_hash: "h-link".into(),
            display_name: Some("Preview Endpoint".into()),
            preview_text: "https://example.invalid/ipaste".into(),
            text: "https://example.invalid/ipaste".into(),
            source_app: None,
            last_captured_at: "2026-12-20T00:00:00Z".into(),
            favorite_count: 0,
            is_pinned: false,
        },
        ClipItem {
            id: "c-code".into(),
            clip_type: "text".into(),
            content_hash: "h-code".into(),
            display_name: Some("Rust Snippet".into()),
            preview_text: "fn main() { println!(\"ok\"); }".into(),
            text: "fn main() {\n    println!(\"ok\");\n}".into(),
            source_app: None,
            last_captured_at: "2026-12-20T00:00:00Z".into(),
            favorite_count: 0,
            is_pinned: false,
        },
    ];

    vcx.update(|_window, cx| {
        view.update(cx, |panel, cx| {
            panel.dispatch(
                PanelEvent::HistoryPageLoaded {
                    request_id: 0,
                    page: ClipPage {
                        clips: items,
                        has_more: false,
                        total_count: 3,
                        all_count: 3,
                        text_count: 3,
                        image_count: 0,
                    },
                    append: false,
                },
                cx,
            );
        });
    });
    vcx.run_until_parked();

    // 在浅色/深色主题间轮询选中色值、链接、代码三类条目，验证检查器与行渲染无 panic
    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        for id in ["c-color", "c-link", "c-code"] {
            vcx.update(|_window, cx| {
                view.update(cx, |panel, cx| {
                    panel.theme_mode = mode;
                    panel.dispatch(PanelEvent::SelectItem(id.into()), cx);
                });
            });
            vcx.run_until_parked();
        }
    }
    assert_eq!(
        vcx.read(|app| view
            .read(app)
            .state
            .selected_id
            .as_deref()
            .map(str::to_string)),
        Some("c-code".to_string())
    );
}

fn wait_for_condition(
    vcx: &mut gpui::VisualTestContext,
    mut pred: impl FnMut(&mut gpui::VisualTestContext) -> bool,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    loop {
        vcx.run_until_parked();
        if pred(vcx) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for background worker to deliver GPUI state update"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[gpui::test]
fn backspace_on_empty_search_and_category_item_deletes_selected_clip(cx: &mut TestAppContext) {
    cx.update(ipaste_gpui::bind_keys);
    let dir = tempfile::tempdir().expect("tempdir");
    let app_ctx =
        ipaste_gpui::app::start_preview_context(dir.path().to_path_buf()).expect("preview ctx");
    let commands = app_ctx.commands();
    assert_eq!(commands.seed_demo_if_empty().recv().expect("seed demo"), 8);

    let (view, vcx) =
        cx.add_window_view(|window, cx| MainPanelWindow::new(Some(commands.clone()), window, cx));
    wait_for_condition(vcx, |vcx| {
        vcx.read(|app| view.read(app).state.page.clips.len() == 8)
    });

    let first_id = vcx
        .read(|app| view.read(app).state.selected_id.clone())
        .expect("initial selection");
    // 在空搜索框聚焦时发送真实 Backspace 按键，验证 BackspaceOnEmpty → 删除历史记录整条链路
    vcx.simulate_keystrokes("backspace");
    wait_for_condition(vcx, |vcx| {
        vcx.read(|app| view.read(app).state.visible_ids())
            .iter()
            .all(|id| id != &first_id)
    });
    assert_eq!(
        commands
            .snapshot()
            .recv()
            .expect("snapshot")
            .page
            .total_count,
        7
    );

    // 切换到第 1 个分类并删除当前选中快照
    let first_cat_id = vcx.read(|app| view.read(app).state.categories[0].id.clone());
    vcx.update(|window, cx| {
        view.update(cx, |panel, cx| {
            panel.dispatch_and_run(
                PanelEvent::Command(ipaste_gpui::keyboard::PanelCommand::SelectCategoryIndex {
                    index: 1,
                }),
                window,
                cx,
            );
        });
    });
    wait_for_condition(vcx, |vcx| {
        vcx.read(|app| {
            !view.read(app).state.loading && !view.read(app).state.category_items.is_empty()
        })
    });
    let cat_item_id = vcx
        .read(|app| view.read(app).state.selected_id.clone())
        .expect("category item selection");
    vcx.update(|window, cx| {
        view.update(cx, |panel, cx| {
            panel.dispatch_and_run(
                PanelEvent::Command(ipaste_gpui::keyboard::PanelCommand::Delete),
                window,
                cx,
            );
        });
    });
    wait_for_condition(vcx, |vcx| {
        vcx.read(|app| view.read(app).state.visible_ids())
            .iter()
            .all(|id| id != &cat_item_id)
    });
    assert!(commands
        .list_category_items(first_cat_id)
        .recv()
        .expect("list category items")
        .is_empty());

    app_ctx.shutdown();
}

#[gpui::test]
fn settings_window_persists_data_ocr_shortcuts_and_refreshes_permissions(cx: &mut TestAppContext) {
    use gpui::{KeyDownEvent, Keystroke, Modifiers};
    use ipaste_core::model::{OcrEngine, OcrMode};
    use ipaste_core::util::MASKED_SECRET_SENTINEL;
    use ipaste_gpui::views::settings::data::DataAction;
    use ipaste_gpui::views::settings::ocr::OcrAction;
    use ipaste_gpui::views::settings::permissions::PermissionsAction;
    use ipaste_gpui::views::settings::shortcuts::{ShortcutTarget, ShortcutsAction};
    use ipaste_platform::permissions::PermissionKind;

    let dir = tempfile::tempdir().expect("tempdir");
    let app_ctx =
        ipaste_gpui::app::start_preview_context(dir.path().to_path_buf()).expect("preview ctx");
    let commands = app_ctx.commands();

    let (settings, scx) = cx.add_window_view(SettingsWindow::new);
    scx.update(|window, cx| {
        settings.update(cx, |win, cx| {
            win.set_runtime_handles(Some(commands.clone()), None);
            win.start_runtime_bootstrap(window, cx);
        });
    });
    wait_for_condition(scx, |scx| {
        scx.read(|app| settings.read(app).bootstrap_loaded)
    });

    // Isolated previews cannot inspect or change the real login item.
    for requested in [None, Some(true), Some(false)] {
        assert_eq!(commands.autostart(requested).recv().unwrap(), None);
    }
    wait_for_condition(scx, |v| {
        v.read(|a| {
            settings.read(a).login_item
                == ipaste_gpui::views::settings::general::LoginItem::Unavailable
        })
    });

    // 数据与保留：自定义天数与追加复制超时持久化，非法值被拒绝
    scx.update(|window, cx| {
        settings.update(cx, |win, cx| {
            win.retention_input
                .update(cx, |inp, cx| inp.set_text("14", cx));
            win.handle_data_action(DataAction::ApplyCustomRetention, window, cx);
            win.timeout_input
                .update(cx, |inp, cx| inp.set_text("45", cx));
            win.handle_data_action(DataAction::ApplyCustomTimeout, window, cx);
        });
    });
    wait_for_condition(scx, |scx| {
        let ui_ready = scx.read(|app| {
            let win = settings.read(app);
            win.settings.retention_days == 14
                && win.settings.append_copy_timeout_minutes == 45
                && matches!(win.data_feedback, Some((true, _)))
        });
        let db = commands.snapshot().recv().expect("snap").settings;
        ui_ready && db.retention_days == 14 && db.append_copy_timeout_minutes == 45
    });
    scx.update(|window, cx| {
        settings.update(cx, |win, cx| {
            win.data_feedback = None;
            win.retention_input
                .update(cx, |inp, cx| inp.set_text("0", cx));
            win.handle_data_action(DataAction::ApplyCustomRetention, window, cx);
        });
    });
    scx.run_until_parked();
    assert!(matches!(
        scx.read(|app| settings.read(app).data_feedback.clone()),
        Some((false, _))
    ));
    assert_eq!(
        commands
            .snapshot()
            .recv()
            .expect("snap")
            .settings
            .retention_days,
        14
    );

    // OCR 识别：引擎/精度/语言与 OpenAI 端点保存，返回值和输入框保持脱敏
    scx.update(|window, cx| {
        settings.update(cx, |win, cx| {
            win.handle_ocr_action(OcrAction::SetEngine(OcrEngine::Openai), window, cx);
            win.handle_ocr_action(OcrAction::SetMode(OcrMode::Best), window, cx);
            win.handle_ocr_action(OcrAction::SetLanguage("ja".into()), window, cx);
            win.ocr_name_input
                .update(cx, |inp, cx| inp.set_text("Lab", cx));
            win.ocr_base_url_input.update(cx, |inp, cx| {
                inp.set_text("https://api.example.invalid/v1", cx)
            });
            win.ocr_model_input
                .update(cx, |inp, cx| inp.set_text("gpt-4o-mini", cx));
            win.ocr_api_key_input
                .update(cx, |inp, cx| inp.set_text("sk-test-secret-999", cx));
            win.handle_ocr_action(OcrAction::SaveProfile, window, cx);
        });
    });
    wait_for_condition(scx, |scx| {
        let ui_ready = scx.read(|app| {
            let win = settings.read(app);
            win.settings.ocr_engine == OcrEngine::Openai
                && win.settings.ocr_mode == OcrMode::Best
                && win.ocr_language == "ja"
                && win.settings.cloud_ocr.openai_profiles.len() == 1
                && matches!(win.ocr_feedback, Some((true, _)))
        });
        let snap = commands.snapshot().recv().expect("snap");
        ui_ready
            && snap.settings.cloud_ocr.openai_profiles.len() == 1
            && snap.ocr_language_preference.as_deref() == Some("ja")
    });
    let snap = commands.snapshot().recv().expect("snap");
    assert_eq!(snap.settings.ocr_engine, OcrEngine::Openai);
    assert_eq!(snap.settings.ocr_mode, OcrMode::Best);
    assert_eq!(snap.ocr_language_preference.as_deref(), Some("ja"));
    assert_eq!(
        snap.settings.cloud_ocr.openai_profiles[0].api_key,
        MASKED_SECRET_SENTINEL
    );
    assert!(snap.settings.cloud_ocr.openai_profiles[0].has_api_key);
    assert_eq!(
        scx.read(|app| {
            settings
                .read(app)
                .ocr_api_key_input
                .read(app)
                .text()
                .to_string()
        }),
        MASKED_SECRET_SENTINEL
    );

    // 模拟单击 API Key 输入框后直接保存：仅全选哨兵不清空，原密钥必须保留
    scx.update(|window, cx| {
        settings.update(cx, |win, cx| {
            win.ocr_feedback = None;
            win.ocr_api_key_input
                .update(cx, |inp, cx| inp.focus_from_container(window, cx));
            win.handle_ocr_action(OcrAction::SaveProfile, window, cx);
        });
    });
    wait_for_condition(scx, |scx| {
        scx.read(|app| matches!(settings.read(app).ocr_feedback, Some((true, _))))
    });
    let snap_after = commands.snapshot().recv().expect("snap after refocus save");
    assert!(snap_after.settings.cloud_ocr.openai_profiles[0].has_api_key);

    // 快捷键：录制并保存成功，且拒绝与另一快捷键冲突
    let record_ev = KeyDownEvent {
        keystroke: Keystroke {
            modifiers: Modifiers {
                control: !cfg!(target_os = "macos"),
                platform: cfg!(target_os = "macos"),
                alt: true,
                ..Default::default()
            },
            key: "k".into(),
            key_char: None,
        },
        is_held: false,
    };
    scx.update(|window, cx| {
        settings.update(cx, |win, cx| {
            win.handle_shortcuts_action(
                ShortcutsAction::StartRecording(ShortcutTarget::Panel),
                window,
                cx,
            );
            win.handle_key_down(&record_ev, window, cx);
        });
    });
    assert_eq!(scx.read(|app| settings.read(app).recording_target), None);
    assert_eq!(
        scx.read(|app| settings.read(app).panel_shortcut_draft.clone()),
        "CommandOrControl+Alt+K"
    );
    scx.update(|window, cx| {
        settings.update(cx, |win, cx| {
            win.handle_shortcuts_action(ShortcutsAction::Save(ShortcutTarget::Panel), window, cx);
        });
    });
    wait_for_condition(scx, |scx| {
        let ui_ready = scx.read(|app| {
            let win = settings.read(app);
            win.settings.shortcut == "CommandOrControl+Alt+K"
                && matches!(win.shortcuts_feedback, Some((true, _)))
        });
        ui_ready
            && commands.snapshot().recv().expect("snap").settings.shortcut
                == "CommandOrControl+Alt+K"
    });
    let orig_ocr_shortcut = commands
        .snapshot()
        .recv()
        .expect("snap")
        .settings
        .ocr_shortcut;
    scx.update(|window, cx| {
        settings.update(cx, |win, cx| {
            win.shortcuts_feedback = None;
            win.ocr_shortcut_draft = "CommandOrControl+Alt+K".into();
            win.handle_shortcuts_action(ShortcutsAction::Save(ShortcutTarget::Ocr), window, cx);
        });
    });
    scx.run_until_parked();
    assert!(matches!(
        scx.read(|app| settings.read(app).shortcuts_feedback.clone()),
        Some((false, _))
    ));
    assert_eq!(
        commands
            .snapshot()
            .recv()
            .expect("snap")
            .settings
            .ocr_shortcut,
        orig_ocr_shortcut
    );

    // 系统权限：刷新与请求授权正常返回且不报错
    scx.update(|window, cx| {
        settings.update(cx, |win, cx| {
            win.handle_permissions_action(PermissionsAction::Refresh, window, cx);
        });
    });
    wait_for_condition(scx, |scx| {
        scx.read(|app| matches!(settings.read(app).permissions_feedback, Some((true, _))))
    });
    scx.update(|window, cx| {
        settings.update(cx, |win, cx| {
            win.permissions_feedback = None;
            win.handle_permissions_action(
                PermissionsAction::Request(PermissionKind::Accessibility),
                window,
                cx,
            );
        });
    });
    wait_for_condition(scx, |scx| {
        scx.read(|app| matches!(settings.read(app).permissions_feedback, Some((true, _))))
    });
    assert!(scx.read(|app| {
        let s = settings.read(app);
        s.accessibility_granted && s.screen_recording_granted
    }));

    app_ctx.shutdown();
}

#[gpui::test]
fn settings_ocr_multiline_prompts_round_trip(cx: &mut TestAppContext) {
    use ipaste_core::model::default_openai_ocr_prompts;
    use ipaste_gpui::views::settings::ocr::OcrAction;
    use ipaste_gpui::windows::settings::SettingsSection;

    let dir = tempfile::tempdir().expect("tempdir");
    let app_ctx =
        ipaste_gpui::app::start_preview_context(dir.path().to_path_buf()).expect("preview ctx");
    let commands = app_ctx.commands();
    let (settings, scx) = cx.add_window_view(SettingsWindow::new);
    scx.update(|window, cx| {
        settings.update(cx, |win, cx| {
            win.set_runtime_handles(Some(commands.clone()), None);
            win.select_section(SettingsSection::Ocr, cx);
            win.start_runtime_bootstrap(window, cx);
        });
    });
    wait_for_condition(scx, |scx| {
        scx.read(|app| settings.read(app).bootstrap_loaded)
    });

    // 默认应加载 system + user 两条多行提示词
    scx.read(|app| {
        let win = settings.read(app);
        assert_eq!(win.ocr_prompt_rows.len(), 2);
        assert_eq!(win.ocr_prompt_rows[0].role, "system");
        assert_eq!(win.ocr_prompt_rows[1].role, "user");
        assert!(win.ocr_prompt_rows[0].input.read(app).is_multiline());
        assert!(win.ocr_prompt_rows[1].input.read(app).is_multiline());
    });

    // 修改 system 多行内容、user 内容，新增第 3 条并切换角色后单独保存
    scx.update(|window, cx| {
        settings.update(cx, |win, cx| {
            win.ocr_prompt_rows[0].input.update(cx, |inp, cx| {
                inp.set_text("System line 1\nSystem line 2", cx);
            });
            win.ocr_prompt_rows[1].input.update(cx, |inp, cx| {
                inp.set_text("Read text in {recognition_language}\nKeep tables.", cx);
            });
            win.handle_ocr_action(OcrAction::AddPrompt, window, cx);
            win.ocr_prompt_rows[2].input.update(cx, |inp, cx| {
                inp.set_text("Extra rule: no markdown fence.", cx);
            });
            win.handle_ocr_action(
                OcrAction::SetPromptRole {
                    index: 2,
                    role: "system".into(),
                },
                window,
                cx,
            );
            win.handle_ocr_action(OcrAction::SavePrompts, window, cx);
        });
    });
    wait_for_condition(scx, |scx| {
        scx.read(|app| matches!(settings.read(app).ocr_feedback, Some((true, _))))
            && commands
                .snapshot()
                .recv()
                .expect("snap")
                .settings
                .cloud_ocr
                .custom_prompts
                .len()
                == 3
    });
    let snap3 = commands.snapshot().recv().expect("snap3");
    assert_eq!(snap3.settings.cloud_ocr.custom_prompts[0].role, "system");
    assert_eq!(
        snap3.settings.cloud_ocr.custom_prompts[0].content,
        "System line 1\nSystem line 2"
    );
    assert_eq!(snap3.settings.cloud_ocr.custom_prompts[1].role, "user");
    assert_eq!(
        snap3.settings.cloud_ocr.custom_prompts[1].content,
        "Read text in {recognition_language}\nKeep tables."
    );
    assert_eq!(snap3.settings.cloud_ocr.custom_prompts[2].role, "system");
    assert_eq!(
        snap3.settings.cloud_ocr.custom_prompts[2].content,
        "Extra rule: no markdown fence."
    );

    // 删除第 3 条并再次保存
    scx.update(|window, cx| {
        settings.update(cx, |win, cx| {
            win.ocr_feedback = None;
            win.handle_ocr_action(OcrAction::RemovePrompt(2), window, cx);
            win.handle_ocr_action(OcrAction::SavePrompts, window, cx);
        });
    });
    wait_for_condition(scx, |scx| {
        scx.read(|app| matches!(settings.read(app).ocr_feedback, Some((true, _))))
            && commands
                .snapshot()
                .recv()
                .expect("snap")
                .settings
                .cloud_ocr
                .custom_prompts
                .len()
                == 2
    });

    // 恢复默认提示词
    scx.update(|window, cx| {
        settings.update(cx, |win, cx| {
            win.handle_ocr_action(OcrAction::ResetPrompts, window, cx);
        });
    });
    let defaults = default_openai_ocr_prompts();
    scx.read(|app| {
        let win = settings.read(app);
        assert_eq!(win.ocr_prompt_rows.len(), defaults.len());
        for (row, expected) in win.ocr_prompt_rows.iter().zip(defaults.iter()) {
            assert_eq!(row.role, expected.role);
            assert_eq!(row.input.read(app).text(), expected.content);
        }
    });

    app_ctx.shutdown();
}

#[gpui::test]
fn main_panel_paginates_across_multiple_pages_via_scroll_and_page_down(cx: &mut TestAppContext) {
    use gpui::{
        point, px, size, AppContext, Bounds, VisualTestContext, WindowBounds, WindowOptions,
    };
    use ipaste_core::credentials::InMemoryCredentialStore;
    use ipaste_core::model::CapturedClipboardItem;
    use ipaste_core::store::Store;
    use ipaste_core::util::hash_text;
    use ipaste_gpui::keyboard::PanelCommand;
    use std::sync::Arc;

    let dir = tempfile::tempdir().expect("tempdir");
    let app_ctx =
        ipaste_gpui::app::start_preview_context(dir.path().to_path_buf()).expect("preview ctx");

    // 向隔离 SQLite 库写入 130 条记录，覆盖首屏 20 条、分页 20 -> 100 -> 130 与搜索分页 80 -> 130
    {
        let seed_store = Store::open(
            app_ctx.paths().store_paths(),
            Arc::new(InMemoryCredentialStore::new()),
        )
        .expect("open seed store");
        for i in 0..130 {
            let text = format!("paginate-clip-{i:03}");
            seed_store
                .insert_captured_item(CapturedClipboardItem {
                    clip_type: "text".into(),
                    content_hash: hash_text(&text),
                    display_name: None,
                    preview_text: text.clone(),
                    text,
                    image_bytes: None,
                })
                .expect("insert clip");
        }
    }

    let commands = app_ctx.commands();
    let win = cx
        .update(|cx| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(560.), px(620.)),
                    ))),
                    ..Default::default()
                },
                |window, cx| cx.new(|cx| MainPanelWindow::new(Some(commands.clone()), window, cx)),
            )
        })
        .expect("open 560x620 main panel");
    let panel = win.root(cx).expect("root main panel");
    let mut pcx = VisualTestContext::from_window(win.into(), cx);
    let pcx = &mut pcx;
    wait_for_condition(pcx, |pcx| {
        pcx.read(|app| {
            let p = panel.read(app);
            p.state.page.clips.len() == 20
                && p.state.page.has_more
                && p.state.page.total_count == 130
        })
    });

    // 通过 page_list_by 翻页：scroll_anchor 应前进且在加载下一页后不复位为 0
    pcx.update(|window, cx| {
        panel.update(cx, |p, cx| {
            p.page_list_by(1, window, cx);
        });
    });
    pcx.run_until_parked();
    let anchor_after_page = pcx.read(|app| panel.read(app).state.scroll_anchor);
    assert!(
        anchor_after_page > 0,
        "向下翻页后 scroll_anchor 应大于 0，实际 {anchor_after_page}"
    );
    pcx.update(|_window, cx| {
        panel.update(cx, |p, cx| {
            p.dispatch(PanelEvent::ActionToast("noop".into()), cx);
        });
    });
    assert_eq!(
        pcx.read(|app| panel.read(app).state.scroll_anchor),
        anchor_after_page,
        "非导航事件不应将已滚动的视口拉回选中项"
    );

    // 继续翻页/滚动触发加载更多直到全部 130 条加载完毕
    for _ in 0..25 {
        let done = pcx.read(|app| {
            let p = panel.read(app);
            p.state.page.clips.len() >= 130 && !p.state.page.has_more
        });
        if done {
            break;
        }
        pcx.update(|window, cx| {
            panel.update(cx, |p, cx| {
                p.page_list_by(1, window, cx);
            });
        });
        wait_for_condition(pcx, |pcx| {
            pcx.read(|app| !panel.read(app).state.loading_more)
        });
    }
    pcx.read(|app| {
        let p = panel.read(app);
        assert_eq!(p.state.page.clips.len(), 130);
        assert!(!p.state.page.has_more);
        assert!(
            p.state.scroll_anchor > 0,
            "加载更多后 scroll_anchor 不得被重置为 0"
        );
        assert!(
            p.last_rendered_row_count > 0 && p.last_rendered_row_count < 40,
            "分页加载后仍应保持虚拟列表有界渲染，实际 {}",
            p.last_rendered_row_count
        );
    });

    // 键盘 PageMove 向下应到达最后一条而不回绕到索引 0
    for _ in 0..30 {
        pcx.update(|window, cx| {
            panel.update(cx, |p, cx| {
                p.dispatch_and_run(
                    PanelEvent::Command(PanelCommand::PageMove { delta: 1 }),
                    window,
                    cx,
                );
            });
        });
    }
    pcx.run_until_parked();
    assert_eq!(
        pcx.read(|app| panel.read(app).state.selected_index()),
        Some(129)
    );

    let refresh_deep_page = |pcx: &mut VisualTestContext| {
        let (selected, top) = pcx.read(|app| {
            let s = &panel.read(app).state;
            (
                s.selected_id.clone(),
                s.row_id(s.scroll_anchor).unwrap().to_owned(),
            )
        });
        pcx.update(|window, cx| {
            panel.update(cx, |p, cx| {
                p.process_events(
                    vec![ipaste_core::events::AppEvent::ListRefreshRequested { generation: 3 }],
                    false,
                    None,
                    window,
                    cx,
                );
            })
        });
        wait_for_condition(pcx, |pcx| pcx.read(|app| !panel.read(app).state.loading));
        pcx.read(|app| {
            let s = &panel.read(app).state;
            assert_eq!(s.selected_id, selected, "后台刷新不能切换已选中的条目");
            assert_eq!(
                s.row_id(s.scroll_anchor),
                Some(top.as_str()),
                "应保留首个可见条目"
            );
            assert_eq!(s.row_count(), 130);
        });
    };
    refresh_deep_page(pcx);

    // 搜索结果同样支持追加分页（80 -> 130）而不丢失第一页
    pcx.update(|window, cx| {
        panel.update(cx, |p, cx| {
            p.dispatch_and_run(
                PanelEvent::SearchTextChanged("paginate-clip-".into()),
                window,
                cx,
            );
        });
    });
    wait_for_condition(pcx, |pcx| {
        pcx.read(|app| {
            let p = panel.read(app);
            !p.state.loading && p.state.page.clips.len() == 80 && p.state.page.has_more
        })
    });
    pcx.update(|window, cx| {
        panel.update(cx, |p, cx| {
            p.dispatch_and_run(PanelEvent::LoadMoreHistory, window, cx);
        });
    });
    wait_for_condition(pcx, |pcx| {
        pcx.read(|app| {
            let p = panel.read(app);
            !p.state.loading_more && p.state.page.clips.len() == 130 && !p.state.page.has_more
        })
    });
    assert_eq!(pcx.read(|app| panel.read(app).state.page.clips.len()), 130);
    pcx.update(|w, cx| {
        panel.update(cx, |p, cx| {
            let id = p.state.row_id(116).unwrap().to_owned();
            p.dispatch_and_run(PanelEvent::SelectItem(id), w, cx);
            p.scroll_list_by(12, w, cx);
        })
    });
    refresh_deep_page(pcx);

    // A large sync can push the old selection beyond the refreshed prefix.
    // Do not redirect the next shortcut to the first new row.
    let original = pcx.read(|app| panel.read(app).state.row_id(129).unwrap().to_owned());
    pcx.update(|w, cx| {
        panel.update(cx, |p, cx| {
            let id = p.state.row_id(129).unwrap().to_owned();
            p.dispatch_and_run(PanelEvent::SelectItem(id), w, cx);
        })
    });
    let seed = Store::open(
        app_ctx.paths().store_paths(),
        Arc::new(InMemoryCredentialStore::new()),
    )
    .unwrap();
    seed.connect()
        .unwrap()
        .execute_batch(
            "WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM seq WHERE i<110)
         INSERT INTO clips(id,clip_type,content_hash,preview_text,text,last_captured_at)
         SELECT 'batch-'||i,'text','batch-hash-'||i,'paginate-clip-batch','paginate-clip-batch-'||i,
         '2099-01-01T00:00:00Z' FROM seq",
        )
        .unwrap();
    pcx.update(|window, cx| {
        panel.update(cx, |p, cx| {
            p.dispatch_and_run(PanelEvent::Refresh, window, cx)
        })
    });
    wait_for_condition(pcx, |pcx| pcx.read(|app| !panel.read(app).state.loading));
    pcx.update(|_, cx| {
        panel.update(cx, |p, cx| {
            assert_eq!(p.state.page.total_count, 240);
            assert!(p.state.page.has_more);
            assert!(p.state.selected_id.is_none());
            for cmd in [
                PanelCommand::Delete,
                PanelCommand::Activate,
                PanelCommand::Copy,
            ] {
                assert!(p.dispatch(PanelEvent::Command(cmd), cx).is_empty());
            }
        })
    });
    // A second refresh must not silently select the first row either.
    pcx.update(|w, cx| panel.update(cx, |p, cx| p.dispatch_and_run(PanelEvent::Refresh, w, cx)));
    wait_for_condition(pcx, |v| v.read(|app| !panel.read(app).state.loading));
    assert!(pcx.read(|app| panel.read(app).state.selected_id.is_none()));
    pcx.update(|w, cx| {
        panel.update(cx, |p, cx| {
            p.dispatch_and_run(PanelEvent::LoadMoreHistory, w, cx)
        })
    });
    wait_for_condition(pcx, |v| v.read(|app| !panel.read(app).state.loading_more));
    assert_eq!(
        pcx.read(|app| panel.read(app).state.selected_id.clone()),
        Some(original)
    );
    app_ctx.shutdown();
}

#[gpui::test]
fn rapid_reopen_releases_old_panels_even_with_queries_in_flight(cx: &mut TestAppContext) {
    use gpui::{AppContext, VisualTestContext, WindowOptions};
    let dir = tempfile::tempdir().unwrap();
    let app = ipaste_gpui::app::start_preview_context(dir.path().to_owned()).unwrap();
    let commands = app.commands();
    commands.seed_demo_if_empty().recv().unwrap();
    let mut closed = Vec::new();
    let mut inputs = Vec::new();
    for i in 0..100 {
        let win = cx
            .update(|app| {
                app.open_window(WindowOptions::default(), |w, app| {
                    app.new(|cx| MainPanelWindow::new(Some(commands.clone()), w, cx))
                })
            })
            .unwrap();
        let panel = win.root(cx).unwrap();
        closed.push(panel.downgrade());
        inputs.push(cx.update(|cx| panel.read(cx).search_input.downgrade()));
        let mut vcx = VisualTestContext::from_window(win.into(), cx);
        vcx.update(|w, cx| {
            panel.update(cx, |p, cx| {
                p.dispatch_and_run(PanelEvent::SearchTextChanged(format!("gone-{i}")), w, cx)
            });
            w.remove_window();
        });
    }
    let (panel, vcx) =
        cx.add_window_view(|w, cx| MainPanelWindow::new(Some(commands.clone()), w, cx));
    wait_for_condition(vcx, |v| v.read(|a| !panel.read(a).state.loading));
    vcx.run_until_parked();
    assert!(closed.iter().all(|old| old.upgrade().is_none()));
    assert!(inputs.iter().all(|old| old.upgrade().is_none()));
    let batch = vec![ipaste_core::events::AppEvent::ListRefreshRequested { generation: 100 }];
    vcx.update(|w, cx| panel.update(cx, |p, cx| p.process_events(batch, false, None, w, cx)));
    wait_for_condition(vcx, |v| v.read(|a| !panel.read(a).state.loading));
    assert_eq!(vcx.read(|a| panel.read(a).state.row_count()), 8);
    app.shutdown();
}

#[gpui::test]
fn reopened_main_panel_paginates_to_bottom_without_stale_request_id_freeze(
    cx: &mut TestAppContext,
) {
    use gpui::{
        point, px, size, AppContext, Bounds, VisualTestContext, WindowBounds, WindowOptions,
    };
    use ipaste_core::credentials::InMemoryCredentialStore;
    use ipaste_core::model::CapturedClipboardItem;
    use ipaste_core::store::Store;
    use ipaste_core::util::hash_text;
    use std::sync::Arc;

    let dir = tempfile::tempdir().expect("tempdir");
    let app_ctx =
        ipaste_gpui::app::start_preview_context(dir.path().to_path_buf()).expect("preview ctx");

    {
        let seed_store = Store::open(
            app_ctx.paths().store_paths(),
            Arc::new(InMemoryCredentialStore::new()),
        )
        .expect("open seed store");
        for i in 0..130 {
            let text = format!("reopen-clip-{i:03}");
            seed_store
                .insert_captured_item(CapturedClipboardItem {
                    clip_type: "text".into(),
                    content_hash: hash_text(&text),
                    display_name: None,
                    preview_text: text.clone(),
                    text,
                    image_bytes: None,
                })
                .expect("insert clip");
        }
    }

    let commands = app_ctx.commands();
    let panel1_opts = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(0.), px(0.)),
            size(px(560.), px(620.)),
        ))),
        ..Default::default()
    };
    let win1 = cx
        .update(|cx| {
            cx.open_window(panel1_opts, |window, cx| {
                cx.new(|cx| MainPanelWindow::new(Some(commands.clone()), window, cx))
            })
        })
        .expect("open panel 1");
    let panel1 = win1.root(cx).expect("root panel 1");
    let mut pcx1 = VisualTestContext::from_window(win1.into(), cx);
    wait_for_condition(&mut pcx1, |pcx| {
        pcx.read(|app| {
            let p = panel1.read(app);
            p.state.page.clips.len() == 20 && p.state.page.has_more
        })
    });

    // 在首个面板实例中翻页直到全部 130 条加载完，推进 AppCommands 全局最新请求 ID
    for _ in 0..25 {
        let done = pcx1.read(|app| {
            let p = panel1.read(app);
            p.state.page.clips.len() == 130 && !p.state.page.has_more
        });
        if done {
            break;
        }
        pcx1.update(|window, cx| {
            panel1.update(cx, |p, cx| {
                p.page_list_by(1, window, cx);
            });
        });
        wait_for_condition(&mut pcx1, |pcx| {
            pcx.read(|app| !panel1.read(app).state.loading_more)
        });
    }
    assert!(commands.current_query_request_id() >= 2);
    pcx1.update(|window, _cx| {
        window.remove_window();
    });
    pcx1.run_until_parked();
    drop(pcx1);

    // 复用同一 AppCommands 重新打开第二个主面板（模拟关闭后 Ctrl+Shift+V 重开）
    let panel2_opts = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(0.), px(0.)),
            size(px(560.), px(620.)),
        ))),
        ..Default::default()
    };
    let win2 = cx
        .update(|cx| {
            cx.open_window(panel2_opts, |window, cx| {
                cx.new(|cx| MainPanelWindow::new(Some(commands.clone()), window, cx))
            })
        })
        .expect("open panel 2");
    let panel2 = win2.root(cx).expect("root panel 2");
    let mut pcx2 = VisualTestContext::from_window(win2.into(), cx);
    wait_for_condition(&mut pcx2, |pcx| {
        pcx.read(|app| {
            let p = panel2.read(app);
            p.state.page.clips.len() == 20
                && p.state.page.has_more
                && p.state.page.total_count == 130
                && !p.state.loading_more
        })
    });

    // 模拟 Windows 鼠标滚轮每格 3 行持续下滑，必须能加载完 130 条并滚动到真实底部
    for _ in 0..60 {
        pcx2.update(|window, cx| {
            panel2.update(cx, |p, cx| {
                p.scroll_list_by(3, window, cx);
            });
        });
        wait_for_condition(&mut pcx2, |pcx| {
            pcx.read(|app| !panel2.read(app).state.loading_more)
        });
    }
    pcx2.read(|app| {
        let p = panel2.read(app);
        assert_eq!(p.state.page.clips.len(), 130);
        assert!(!p.state.page.has_more);
        assert!(!p.state.loading_more);
        assert!(
            p.state.scroll_anchor >= 120,
            "重开面板持续滚轮下滑应抵达真实底部，实际 anchor={}",
            p.state.scroll_anchor
        );
    });

    app_ctx.shutdown();
}

#[gpui::test]
fn clipboard_image_renders_in_inspector_and_viewer_supports_zoom_rotate_copy(
    cx: &mut TestAppContext,
) {
    use gpui::{
        point, px, size, AppContext, Bounds, VisualTestContext, WindowBounds, WindowOptions,
    };
    use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
    use ipaste_core::credentials::InMemoryCredentialStore;
    use ipaste_core::model::CapturedClipboardItem;
    use ipaste_core::store::Store;
    use ipaste_core::util::hash_bytes;
    use std::sync::Arc;

    let dir = tempfile::tempdir().expect("tempdir");
    let app_ctx =
        ipaste_gpui::app::start_preview_context(dir.path().to_path_buf()).expect("preview ctx");

    // 合成 64x32 PNG 写入隔离库
    let rgba = vec![40u8; 64 * 32 * 4];
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(&rgba, 64, 32, ExtendedColorType::Rgba8)
        .expect("encode png");

    let (inserted, _, _) = {
        let seed_store = Store::open(
            app_ctx.paths().store_paths(),
            Arc::new(InMemoryCredentialStore::new()),
        )
        .expect("open seed store");
        seed_store
            .insert_captured_item(CapturedClipboardItem {
                clip_type: "image".into(),
                content_hash: hash_bytes(&png),
                display_name: None,
                preview_text: "64 x 32".into(),
                text: String::new(),
                image_bytes: Some(png),
            })
            .expect("insert image clip")
    };
    assert_eq!(inserted.clip_type, "image");
    assert!(std::path::Path::new(&inserted.text).is_file());

    let commands = app_ctx.commands();
    let panel_opts = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(0.), px(0.)),
            size(px(560.), px(620.)),
        ))),
        ..Default::default()
    };
    let panel_win = cx
        .update(|cx| {
            cx.open_window(panel_opts, |window, cx| {
                cx.new(|cx| MainPanelWindow::new(Some(commands.clone()), window, cx))
            })
        })
        .expect("open main panel");
    let panel = panel_win.root(cx).expect("root panel");
    let mut pcx = VisualTestContext::from_window(panel_win.into(), cx);
    wait_for_condition(&mut pcx, |pcx| {
        pcx.read(|app| panel.read(app).state.page.clips.len() == 1)
    });
    pcx.run_until_parked();

    commands
        .update_settings(ipaste_core::model::SettingsPatch {
            language: Some(ipaste_core::model::Language::En),
            ..Default::default()
        })
        .recv()
        .unwrap();
    // 打开查看器并加载图片，验证解码、缩放、旋转、重置与复制链路
    let (viewer, vcx) = cx.add_window_view(|window, cx| {
        ClipViewerWindow::new_with_commands(Some(commands.clone()), window, cx)
    });
    let item_clone = inserted.clone();
    vcx.update(|_window, cx| {
        viewer.update(cx, |v, cx| {
            v.dispatch(
                ViewerEvent::Open(ViewerHandoff {
                    item_id: item_clone.id.clone(),
                    collection: CollectionKind::History,
                    original_history_id: Some(item_clone.id.clone()),
                    request_id: 1,
                }),
                cx,
            );
            v.dispatch(
                ViewerEvent::ItemLoaded {
                    request_id: 1,
                    result: Ok(Some(item_clone)),
                },
                cx,
            );
        });
    });
    wait_for_condition(vcx, |vcx| {
        vcx.read(|app| {
            let v = viewer.read(app);
            !v.image_loading && v.render_image.is_some()
        })
    });
    vcx.read(|app| {
        let v = viewer.read(app);
        assert_eq!(v.rendered_size, Some((64, 32)));
        assert_eq!(v.state.zoom_percent, 100);
        assert_eq!(v.state.rotation_degrees, 0);
        assert!(v.image_error.is_none());
    });

    // 反复旋转后，旧渲染图应随换帧释放。
    for _ in 0..8 {
        let old = vcx.read(|app| Arc::downgrade(viewer.read(app).render_image.as_ref().unwrap()));
        vcx.update(|_, cx| {
            viewer.update(cx, |v, cx| {
                v.dispatch(ViewerEvent::RotateClockwise, cx);
            })
        });
        wait_for_condition(vcx, |v| v.read(|a| !viewer.read(a).image_loading));
        redraw(vcx);
        assert!(old.upgrade().is_none());
    }

    // 放大并顺时针旋转 90°，验证旋转后宽高互换为 32x64
    vcx.update(|_window, cx| {
        viewer.update(cx, |v, cx| {
            v.dispatch(ViewerEvent::ZoomIn, cx);
            v.dispatch(ViewerEvent::RotateClockwise, cx);
        });
    });
    wait_for_condition(vcx, |vcx| {
        vcx.read(|app| viewer.read(app).rendered_size == Some((32, 64)))
    });
    assert_eq!(vcx.read(|app| viewer.read(app).state.zoom_percent), 125);
    assert_eq!(vcx.read(|app| viewer.read(app).state.rotation_degrees), 90);

    // 复位缩放并执行复制（隔离 Preview NoopClipboardPort，不碰系统剪贴板）
    vcx.update(|_window, cx| {
        viewer.update(cx, |v, cx| {
            v.dispatch(ViewerEvent::ResetZoom, cx);
            v.copy_current_item(cx);
        });
    });
    vcx.run_until_parked();
    vcx.read(|app| {
        let v = viewer.read(app);
        assert_eq!(v.state.zoom_percent, 100);
        assert_eq!(v.pan_offset, (0.0, 0.0));
        assert!(v.state.error.is_none());
    });

    wait_for_condition(vcx, |v| {
        v.read(|app| viewer.read(app).language == ipaste_core::model::Language::En)
    });
    // 图片按用户当前选择的语言送入结果窗，不复制、不创建额外历史。
    commands
        .update_ocr_language_preference("ja".into())
        .recv()
        .unwrap();
    vcx.simulate_resize(size(px(420.), px(480.)));
    redraw(vcx);
    let cloud = vcx.debug_bounds("viewer-ocr-cloud").unwrap();
    vcx.simulate_click(cloud.center(), Modifiers::default());
    wait_for_condition(vcx, |v| {
        v.read(|app| {
            viewer.read(app).state.error.as_deref()
                == Some("Configure cloud OCR in Settings first.")
        })
    });
    assert!(vcx.read(|app| app
        .windows()
        .iter()
        .all(|h| h.downcast::<OcrResultWindow>().is_none())));
    redraw(vcx);
    #[cfg(not(windows))]
    assert!(vcx.debug_bounds("viewer-ocr-local").is_none());
    #[cfg(windows)]
    {
        let local = vcx.debug_bounds("viewer-ocr-local").unwrap();
        let cloud = vcx.debug_bounds("viewer-ocr-cloud").unwrap();
        assert!(local.right() <= cloud.left() && cloud.right() <= px(420.));
        vcx.simulate_click(local.center(), Modifiers::default());
        vcx.simulate_keystrokes("o");
        wait_for_condition(vcx, |v| {
            v.read(|app| {
                app.windows()
                    .iter()
                    .filter_map(|h| h.downcast::<OcrResultWindow>())
                    .any(|h| h.read(app).is_ok_and(|view| view.missing_models))
            })
        });
        let (result_window, generation) = vcx.read(|app| {
            let results: Vec<_> = app
                .windows()
                .iter()
                .filter_map(|h| h.downcast::<OcrResultWindow>())
                .collect();
            assert_eq!(results.len(), 1);
            let state = &results[0].read(app).unwrap().state;
            assert_eq!(state.item_id.as_deref(), Some(inserted.id.as_str()));
            assert_eq!(state.selected_language, OcrLanguage::Ja);
            assert_eq!(state.selected_engine, OcrEngineId::Local);
            assert!(!state.auto_copy_on_complete);
            assert!(state.last_clipboard_write.is_none());
            (results[0], state.generation)
        });
        // 失败后允许原窗重试，后续请求不会再开第二个结果窗口。
        vcx.simulate_keystrokes("o");
        wait_for_condition(vcx, |v| {
            v.read(|app| {
                let result = result_window.read(app).unwrap();
                result.state.generation == generation + 1 && result.missing_models
            })
        });
        assert!(vcx.read(|app| viewer.read(app).state.error.is_none()));
    }
    assert_eq!(commands.snapshot().recv().unwrap().page.total_count, 1);

    // Closing must release the displayed frame even if another entity handle
    // still exists. A later load must not reuse the old image.
    let old = vcx.read(|app| Arc::downgrade(viewer.read(app).render_image.as_ref().unwrap()));
    vcx.update(|_, cx| {
        viewer.update(cx, |v, cx| {
            v.dispatch(ViewerEvent::RequestClose, cx);
            assert!(v.render_image.is_none());
            assert!(v.rendered_size.is_none());
            assert!(!v.image_loading);
        });
    });
    redraw(vcx);
    assert!(old.upgrade().is_none());

    // 不存在的图片路径必须优雅降级为错误态，不 panic
    let mut missing_item = inserted;
    missing_item.id = "missing-img".into();
    missing_item.text = dir
        .path()
        .join("does-not-exist.png")
        .to_string_lossy()
        .to_string();
    vcx.update(|_window, cx| {
        viewer.update(cx, |v, cx| {
            v.dispatch(
                ViewerEvent::Open(ViewerHandoff {
                    item_id: missing_item.id.clone(),
                    collection: CollectionKind::History,
                    original_history_id: Some(missing_item.id.clone()),
                    request_id: 2,
                }),
                cx,
            );
            v.dispatch(
                ViewerEvent::ItemLoaded {
                    request_id: 2,
                    result: Ok(Some(missing_item)),
                },
                cx,
            );
        });
    });
    wait_for_condition(vcx, |vcx| {
        vcx.read(|app| {
            let v = viewer.read(app);
            !v.image_loading && v.image_error.is_some()
        })
    });
    assert!(vcx.read(|app| viewer.read(app).render_image.is_none()));

    app_ctx.shutdown();
}

#[gpui::test]
fn pause_capture_tracks_tray_state_and_survives_reopening_panel(cx: &mut TestAppContext) {
    cx.update(ipaste_gpui::bind_keys);
    let dir = tempfile::tempdir().unwrap();
    let app = ipaste_gpui::app::start_preview_context(dir.path().to_owned()).unwrap();
    let sync = app.sync();
    sync.set_append_copy(true);
    let (panel, win) =
        cx.add_window_view(|w, cx| MainPanelWindow::new(Some(app.commands()), w, cx));
    wait_for_condition(win, |v| v.read(|a| !panel.read(a).state.loading));
    win.simulate_resize(size(px(420.), px(480.)));
    redraw(win);
    let button = win.debug_bounds("panel-capture").unwrap();
    win.simulate_click(button.center(), Modifiers::default());
    win.run_until_parked();
    assert!(sync.capture_paused());
    assert!(!sync.append_enabled());
    assert!(!win.read(|a| panel.read(a).state.is_listening));
    win.update(|w, _| w.remove_window());
    win.run_until_parked();
    let (again, win) =
        cx.add_window_view(|w, cx| MainPanelWindow::new(Some(app.commands()), w, cx));
    wait_for_condition(win, |v| v.read(|a| !again.read(a).state.loading));
    assert!(!win.read(|a| again.read(a).state.is_listening));
    win.simulate_keystrokes("ctrl-shift-p");
    assert!(!sync.capture_paused());
    let resumed = win.read(|a| again.read(a).state.toast.clone());
    sync.set_capture_paused(true);
    win.update(|w, cx| again.update(cx, |p, cx| p.process_events(vec![], false, None, w, cx)));
    assert!(!win.read(|a| again.read(a).state.is_listening));
    let paused = win.read(|a| again.read(a).state.toast.clone());
    assert!(
        paused.is_some() && paused != resumed,
        "tray changes must replace a stale status"
    );
}

#[gpui::test]
fn viewer_ocr_ignores_late_missing_model_and_never_auto_copies(cx: &mut TestAppContext) {
    let (result, win) = cx.add_window_view(OcrResultWindow::new);
    win.update(|_, cx| {
        result.update(cx, |r, cx| {
            r.start_for_viewer(vec![], "saved-image".into(), OcrLanguage::Ja, cx);
            let mut old = ocr_completed(r.state.generation, "");
            old.error = Some(ipaste_ocr::types::OcrError::ModelNotInstalled);
            r.dispatch(OcrUiEvent::SelectLanguage(OcrLanguage::En), cx);
            r.dispatch(OcrUiEvent::RecognitionCompleted(old), cx);
            assert!(!r.missing_models);
            assert!(r.state.recognizing);
            assert!(r
                .dispatch(
                    OcrUiEvent::RecognitionCompleted(ocr_completed(
                        r.state.generation,
                        "recognized"
                    )),
                    cx
                )
                .is_empty());
            assert_eq!(r.state.text, "recognized");
            assert!(r.state.last_clipboard_write.is_none());
        })
    });
}

/// 记录 sink 收到的结果（每个手势应恰好投递一次）。
#[derive(Default)]
struct RecordingSink(RefCell<Vec<OverlayOutcome>>);

impl RecordingSink {
    fn new() -> Rc<Self> {
        Rc::new(Self::default())
    }
}

fn outcomes(sink: &Rc<RecordingSink>) -> Vec<OverlayOutcome> {
    sink.0.borrow().clone()
}

fn sink_for(sink: &Rc<RecordingSink>) -> OverlayOutcomeSink {
    let sink = sink.clone();
    Rc::new(move |outcome: OverlayOutcome| sink.0.borrow_mut().push(outcome))
}

#[gpui::test]
fn overlay_reports_logical_rect_for_drag(cx: &mut TestAppContext) {
    let sink = RecordingSink::new();
    let (_, ocx) = cx.add_window_view(|window, cx| {
        OcrOverlayWindow::new(None, Some(sink_for(&sink)), window, cx)
    });
    ocx.simulate_resize(size(px(800.), px(600.)));
    ocx.run_until_parked();

    ocx.simulate_mouse_down(
        point(px(100.), px(50.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    ocx.simulate_mouse_move(
        point(px(60.), px(320.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    ocx.simulate_mouse_up(
        point(px(60.), px(320.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    ocx.run_until_parked();

    assert_eq!(
        outcomes(&sink),
        vec![OverlayOutcome::Confirm(OverlayRect {
            left: 60.0,
            top: 50.0,
            width: 40.0,
            height: 270.0,
        })]
    );
}

#[gpui::test]
fn overlay_escape_cancels(cx: &mut TestAppContext) {
    let sink = RecordingSink::new();
    let (_, ocx) = cx.add_window_view(|window, cx| {
        OcrOverlayWindow::new(None, Some(sink_for(&sink)), window, cx)
    });
    ocx.run_until_parked();

    // Esc 依赖窗口焦点：与生产路径一致，由构造函数内的 focus 步骤保证。
    ocx.simulate_keystrokes("escape");
    ocx.run_until_parked();

    assert_eq!(outcomes(&sink), vec![OverlayOutcome::Cancel]);
}

/// 完成（Confirm / Cancel）之后的事件一律惰性，不重复投递。
#[gpui::test]
fn overlay_events_after_finish_are_inert(cx: &mut TestAppContext) {
    let sink = RecordingSink::new();
    let (_, ocx) = cx.add_window_view(|window, cx| {
        OcrOverlayWindow::new(None, Some(sink_for(&sink)), window, cx)
    });
    ocx.simulate_resize(size(px(800.), px(600.)));
    ocx.run_until_parked();

    ocx.simulate_mouse_down(
        point(px(10.), px(10.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    ocx.simulate_mouse_up(
        point(px(200.), px(120.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    ocx.run_until_parked();
    ocx.simulate_keystrokes("escape");
    ocx.simulate_mouse_down(
        point(px(10.), px(10.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    ocx.simulate_mouse_up(
        point(px(200.), px(120.)),
        MouseButton::Left,
        Modifiers::default(),
    );
    ocx.run_until_parked();

    assert_eq!(outcomes(&sink).len(), 1);
    assert!(matches!(outcomes(&sink)[0], OverlayOutcome::Confirm(_)));
}

// ---- OCR 结果窗（Task 9）----

fn ocr_completed(generation: u64, text: &str) -> OcrResult {
    OcrResult {
        generation,
        text: text.to_string(),
        detected_languages: vec!["auto".into()],
        engine_id: OcrEngineId::Local,
        words: Vec::new(),
        error: None,
    }
}

#[gpui::test]
fn ocr_result_window_shows_text_and_copies_once(cx: &mut TestAppContext) {
    let (w, wcx) = cx.add_window_view(OcrResultWindow::new);
    wcx.update(|_window, cx| {
        w.update(cx, |w, cx| {
            w.dispatch(
                OcrUiEvent::OpenForImage {
                    item_id: "shot-1".into(),
                },
                cx,
            );
            let generation = w.state.generation;
            let effects = w.dispatch(
                OcrUiEvent::RecognitionCompleted(ocr_completed(generation, "hello")),
                cx,
            );
            assert_eq!(
                effects,
                vec![ipaste_gpui::ocr_state::OcrUiEffect::WriteClipboard(
                    "hello".to_string()
                )]
            );
            assert!(w
                .dispatch(
                    OcrUiEvent::RecognitionCompleted(ocr_completed(generation, "duplicate")),
                    cx,
                )
                .is_empty());
        });
    });
    wcx.run_until_parked();
    assert!(wcx.read(|app| w.read(app).state.text == "hello"));
    assert_eq!(
        wcx.read(|app| w.read(app).state.last_clipboard_write.clone()),
        Some("hello".to_string())
    );
}

#[gpui::test]
fn closing_result_window_while_recognizing_never_copies(cx: &mut TestAppContext) {
    let (w, wcx) = cx.add_window_view(OcrResultWindow::new);
    wcx.update(|_window, cx| {
        w.update(cx, |w, cx| {
            w.start_for_screenshot(vec![1, 2, 3], cx);
            assert!(w.state.recognizing);
            let flag = w.in_flight_cancel().expect("识别中应持有在途取消标志");
            let generation = w.state.generation;
            let effects = w.dispatch(OcrUiEvent::CloseWindow, cx);
            assert!(
                effects
                    .iter()
                    .any(|e| matches!(e, ipaste_gpui::ocr_state::OcrUiEffect::CancelJob { .. })),
                "关闭窗口应发出 CancelJob"
            );
            assert!(
                flag.load(std::sync::atomic::Ordering::SeqCst),
                "关闭应置位取消标志"
            );
            assert!(w.in_flight_cancel().is_none(), "关闭后不再持有在途作业");
            w.dispatch(
                OcrUiEvent::RecognitionCompleted(ocr_completed(generation, "late")),
                cx,
            );
        });
    });
    wcx.run_until_parked();
    assert_eq!(
        wcx.read(|app| w.read(app).state.last_clipboard_write.clone()),
        None
    );
}

#[gpui::test]
fn unwired_engine_reports_not_available(cx: &mut TestAppContext) {
    let (w, wcx) = cx.add_window_view(OcrResultWindow::new);
    wcx.update(|window, cx| {
        w.update(cx, |w, cx| {
            w.start_for_screenshot(vec![1, 2, 3], cx);
            let before = w.state.generation;
            // Manga-OCR 本版本尚未接入：不开始识别，给出明确提示，世代不变
            w.handle_action(
                ipaste_gpui::windows::ocr_result::OcrResultAction::SelectEngine(OcrEngineId::Manga),
                window,
                cx,
            );
            assert!(!w.state.recognizing, "未接入引擎不应开始识别");
            assert!(w
                .state
                .error
                .as_deref()
                .is_some_and(|e| e.contains("暂未接入")));
            // 世代前移是有意的：让切换前在途识别的结果被门控丢弃，不会覆盖提示或写入剪贴板
            assert_eq!(
                w.state.generation,
                before + 1,
                "未接入引擎应使在途识别的迟到结果失效"
            );
            let before_cloud = w.state.generation;

            // OpenAI 兼容引擎已接线：选中它应取消在途识别并用新引擎重新开始
            w.handle_action(
                ipaste_gpui::windows::ocr_result::OcrResultAction::SelectEngine(
                    OcrEngineId::Openai,
                ),
                window,
                cx,
            );
            assert!(
                w.state.recognizing,
                "OpenAI 兼容引擎已接线，选中后应开始识别"
            );
            assert_eq!(w.state.selected_engine, OcrEngineId::Openai);
            assert!(w.state.error.is_none(), "不应再提示暂未接入");
            assert_eq!(w.state.generation, before_cloud + 1);
        });
    });
}

#[gpui::test]
fn ocr_result_actions_stay_visible_with_long_text(cx: &mut TestAppContext) {
    let (w, wcx) = cx.add_window_view(OcrResultWindow::new);
    wcx.simulate_resize(size(px(640.), px(520.)));
    wcx.update(|_window, cx| {
        w.update(cx, |w, cx| {
            w.dispatch(
                OcrUiEvent::OpenForImage {
                    item_id: "shot-1".into(),
                },
                cx,
            );
            let generation = w.state.generation;
            let long_text = (0..300)
                .map(|i| format!("line {i} 中文 long enough to wrap across the width"))
                .collect::<Vec<_>>()
                .join("\n");
            w.dispatch(
                OcrUiEvent::RecognitionCompleted(ocr_completed(generation, &long_text)),
                cx,
            );
        });
    });
    wcx.run_until_parked();

    let actions = wcx
        .debug_bounds("ocr-result-actions")
        .expect("底部操作栏应参与布局");
    let bottom = f32::from(actions.origin.y + actions.size.height);
    assert!(bottom <= 520., "操作栏被长文本挤出窗口：bottom {bottom}");
    let text = wcx
        .debug_bounds("ocr-result-text")
        .expect("文本阅读区应参与布局");
    assert!(
        f32::from(text.size.height) < 470.,
        "文本区应自身滚动而不是撑开"
    );
}

#[gpui::test]
fn titlebar_close_cancels_in_flight_recognition(cx: &mut TestAppContext) {
    let (w, wcx) = cx.add_window_view(OcrResultWindow::new);
    wcx.update(|_window, cx| {
        w.update(cx, |w, cx| w.start_for_screenshot(vec![1, 2, 3], cx));
    });
    let flag = wcx
        .read(|app| w.read(app).in_flight_cancel())
        .expect("在途识别");
    assert!(!flag.load(std::sync::atomic::Ordering::SeqCst));
    assert!(wcx.simulate_close(), "标题栏关闭应被放行");
    assert!(
        flag.load(std::sync::atomic::Ordering::SeqCst),
        "标题栏关闭应置位取消标志"
    );
    assert!(!wcx.read(|app| w.read(app).state.window_open));
}

#[gpui::test]
fn escape_closes_result_window_and_cancels(cx: &mut TestAppContext) {
    let (w, wcx) = cx.add_window_view(OcrResultWindow::new);
    wcx.update(|_window, cx| {
        w.update(cx, |w, cx| w.start_for_screenshot(vec![1, 2, 3], cx));
    });
    let flag = wcx
        .read(|app| w.read(app).in_flight_cancel())
        .expect("在途识别");
    wcx.simulate_keystrokes("escape");
    wcx.run_until_parked();
    assert!(
        flag.load(std::sync::atomic::Ordering::SeqCst),
        "Esc 应置位取消标志"
    );
    assert!(!wcx.read(|app| w.read(app).state.window_open));
}

/// 结果窗沿用设置里选中的默认引擎：选了 OpenAI 兼容接口时，识别必须用云端引擎发起，
/// 不能落回本地引擎（否则本地模型未装时报错，云端配置形同虚设）。
#[gpui::test]
fn result_window_uses_the_engine_selected_in_settings(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let app_ctx =
        ipaste_gpui::app::start_preview_context(dir.path().to_path_buf()).expect("preview ctx");
    let commands = app_ctx.commands();
    let mut settings = ipaste_gpui::windows::settings::default_masked_settings();
    settings.ocr_engine = OcrEngine::Openai;
    settings.cloud_ocr.configured = true;
    let (w, wcx) = cx.add_window_view(|window, cx| {
        OcrResultWindow::new_with_runtime(commands, settings, None, window, cx)
    });

    wcx.update(|_window, cx| {
        w.update(cx, |w, cx| w.start_for_screenshot(vec![1, 2, 3], cx));
    });

    let state = wcx.read(|app| w.read(app).state.clone());
    assert_eq!(
        state.selected_engine,
        OcrEngineId::Openai,
        "结果窗应采用设置里选中的引擎"
    );
    assert!(state.error.is_none(), "OpenAI 兼容引擎已接线，不应报未接入");
}

/// 状态在上一帧之后变化时强制重画一帧（`debug_bounds` 只读取已渲染帧）。
fn redraw(cx: &mut gpui::VisualTestContext) {
    cx.refresh().expect("refresh");
    cx.run_until_parked();
}

/// 真实命令层 + 未安装模型：结果窗收到 `ModelNotInstalled` 后显示错误并提供「打开设置」。
#[gpui::test]
fn missing_models_error_offers_settings(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().expect("tempdir");
    let app_ctx =
        ipaste_gpui::app::start_preview_context(dir.path().to_path_buf()).expect("preview ctx");
    let commands = app_ctx.commands();
    let settings = ipaste_gpui::windows::settings::default_masked_settings();
    let (w, wcx) = cx.add_window_view(|window, cx| {
        OcrResultWindow::new_with_runtime(commands, settings, None, window, cx)
    });
    wcx.simulate_resize(size(
        px(ipaste_gpui::windows::ocr_result::OCR_RESULT_DEFAULT_WIDTH),
        px(ipaste_gpui::windows::ocr_result::OCR_RESULT_DEFAULT_HEIGHT),
    ));
    // 1x1 的合法 PNG
    let mut png = Vec::new();
    {
        use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
        PngEncoder::new(&mut png)
            .write_image(&[0, 0, 0, 255], 1, 1, ExtendedColorType::Rgba8)
            .expect("encode png");
    }
    wcx.update(|_window, cx| {
        w.update(cx, |w, cx| w.start_for_screenshot(png, cx));
    });
    // 等后台识别回到窗口
    for _ in 0..200 {
        wcx.run_until_parked();
        if !wcx.read(|app| w.read(app).state.recognizing) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    wcx.run_until_parked();
    let state = wcx.read(|app| w.read(app).state.clone());
    assert!(!state.recognizing, "识别应已结束");
    assert!(state.error.is_some(), "未安装模型应报错");
    assert!(
        wcx.read(|app| w.read(app).missing_models),
        "类型化错误应标记缺模型"
    );
    assert!(state.text.is_empty());
    assert_eq!(state.last_clipboard_write, None);
    wcx.run_until_parked();
    // 状态在上一帧之后才变化：重画一帧再查询布局
    wcx.simulate_resize(size(px(641.), px(520.)));
    assert!(
        wcx.debug_bounds("ocr-result-open-settings").is_some(),
        "未安装模型时应显示「打开设置」"
    );
    assert!(wcx.debug_bounds("ocr-result-copy").is_none());
    assert!(wcx.debug_bounds("ocr-result-retry").is_some());
}

/// 结果窗三段布局（标题行 / 正文 / 操作栏）在 640×520 内依次堆叠、互不重叠，
/// 且操作栏贴底、正文占据剩余高度并自身滚动。
#[gpui::test]
fn ocr_result_layout_stacks_without_overlap_in_every_state(cx: &mut TestAppContext) {
    let (w, wcx) = cx.add_window_view(OcrResultWindow::new);
    wcx.simulate_resize(size(px(640.), px(520.)));
    redraw(wcx);

    let check = |wcx: &mut gpui::VisualTestContext, label: &str| {
        let title = wcx.debug_bounds("ocr-result-title-row").expect("标题行");
        let text = wcx.debug_bounds("ocr-result-text").expect("正文区");
        let actions = wcx.debug_bounds("ocr-result-actions").expect("操作栏");
        let title_bottom = f32::from(title.origin.y + title.size.height);
        let text_bottom = f32::from(text.origin.y + text.size.height);
        let actions_bottom = f32::from(actions.origin.y + actions.size.height);
        assert!(
            f32::from(text.origin.y) >= title_bottom,
            "{label}: 正文不得压住标题行"
        );
        assert!(
            f32::from(actions.origin.y) >= text_bottom,
            "{label}: 操作栏不得压住正文"
        );
        assert!(
            (520. - actions_bottom - 12.).abs() < 1.5,
            "{label}: 操作栏应贴底（底边 {actions_bottom}）"
        );
        assert!(
            f32::from(text.size.height) > 300.,
            "{label}: 正文应占满剩余高度"
        );
    };

    check(wcx, "初始");

    wcx.update(|_window, cx| {
        w.update(cx, |w, cx| {
            w.dispatch(
                OcrUiEvent::OpenForImage {
                    item_id: "shot-1".into(),
                },
                cx,
            )
        })
    });
    redraw(wcx);
    check(wcx, "识别中");

    // 截图抓屏/裁剪失败：即使文案提到「模型未安装」，也不是缺模型，不提供「打开设置」
    wcx.update(|_window, cx| {
        w.update(cx, |w, cx| {
            w.show_error("截图失败：本地 OCR 模型未安装".to_string(), cx)
        })
    });
    redraw(wcx);
    check(wcx, "截图失败");
    assert!(
        !wcx.read(|app| w.read(app).missing_models),
        "截图失败即使文案提到模型也不应标记缺模型"
    );

    // 真正的缺模型：类型化 `ModelNotInstalled` 经 reducer 到达，操作栏有三个按钮
    wcx.update(|_window, cx| {
        w.update(cx, |w, cx| {
            w.start_for_screenshot(vec![1, 2, 3], cx);
            let generation = w.state.generation;
            let mut result = ocr_completed(generation, "");
            result.error = Some(ipaste_ocr::types::OcrError::ModelNotInstalled);
            w.dispatch(OcrUiEvent::RecognitionCompleted(result), cx)
        })
    });
    redraw(wcx);
    check(wcx, "缺模型错误");
    assert!(wcx.read(|app| w.read(app).missing_models));
    assert!(wcx.debug_bounds("ocr-result-open-settings").is_some());

    wcx.update(|_window, cx| {
        w.update(cx, |w, cx| {
            w.handle_action(
                ipaste_gpui::windows::ocr_result::OcrResultAction::SelectEngine(OcrEngineId::Manga),
                _window,
                cx,
            )
        })
    });
    redraw(wcx);
    check(wcx, "未接入引擎");
    // 非缺模型错误不显示「打开设置」。gpui 0.2.2 的 `debug_bounds` 不会在帧间清理
    // 已消失的元素，无法用它断言「不存在」，因此用视图层的同一判定。
    assert!(
        !wcx.read(|app| w.read(app).missing_models),
        "未接入引擎的错误不应标记缺模型"
    );
}

/// Task 9 修复 2：缺模型状态来自类型化错误，而不是错误文案。
#[gpui::test]
fn missing_models_state_is_typed_not_text_matched(cx: &mut TestAppContext) {
    use ipaste_ocr::types::OcrError;
    let (w, wcx) = cx.add_window_view(OcrResultWindow::new);
    wcx.update(|_window, cx| {
        w.update(cx, |w, cx| {
            // 类型化的 ModelNotInstalled ⇒ 提供「打开设置」
            w.start_for_screenshot(vec![1, 2, 3], cx);
            let generation = w.state.generation;
            let mut result = ocr_completed(generation, "");
            result.error = Some(OcrError::ModelNotInstalled);
            w.dispatch(OcrUiEvent::RecognitionCompleted(result), cx);
            assert!(w.missing_models);

            // 新识别开始时清除
            w.start_for_screenshot(vec![1, 2, 3], cx);
            assert!(!w.missing_models);

            // 其他类型化错误不是缺模型
            let generation = w.state.generation;
            let mut result = ocr_completed(generation, "");
            result.error = Some(OcrError::EngineFailed("model not installed".into()));
            w.dispatch(OcrUiEvent::RecognitionCompleted(result), cx);
            assert!(!w.missing_models, "EngineFailed 不是缺模型");

            // 文案相同但来自截图失败的 show_error ⇒ 不是缺模型
            w.start_for_screenshot(vec![1, 2, 3], cx);
            w.dispatch(
                OcrUiEvent::RecognitionCompleted({
                    let mut r = ocr_completed(w.state.generation, "");
                    r.error = Some(OcrError::ModelNotInstalled);
                    r
                }),
                cx,
            );
            assert!(w.missing_models);
            w.show_error("本地 OCR 模型未安装，请先在设置中下载".to_string(), cx);
            assert!(
                !w.missing_models,
                "截图失败即使文案含「模型未安装」也不是缺模型错误"
            );
        });
    });
}

/// Task 9 修复 3：Tab 按视觉顺序依次到达各控件（引擎 → 语言 → 复制 → 关闭），
/// 未接线的引擎不是 Tab 停靠点，到末尾后回到根视图。
#[gpui::test]
fn ocr_result_controls_are_reachable_by_tab(cx: &mut TestAppContext) {
    let (w, wcx) = cx.add_window_view(OcrResultWindow::new);
    wcx.simulate_resize(size(px(640.), px(520.)));
    wcx.run_until_parked();
    wcx.update(|window, cx| {
        w.update(cx, |w, cx| {
            w.start_for_screenshot(vec![1], cx);
            let result = ocr_completed(w.state.generation, "ready");
            w.dispatch(OcrUiEvent::RecognitionCompleted(result), cx);
            w.focus_root(window);
        })
    });

    let focused_id = |wcx: &mut gpui::VisualTestContext| {
        wcx.update(|window, cx| w.read(cx).focused_control_id(window, cx))
    };
    assert_eq!(focused_id(wcx), Some("root"), "初始焦点在根视图");

    let mut visited = Vec::new();
    // 每圈 9 个停靠点，走满两圈需要 18 次 Tab
    for _ in 0..18 {
        wcx.simulate_keystrokes("tab");
        let Some(id) = focused_id(wcx) else {
            break;
        };
        visited.push(id);
    }
    // 标题行（引擎、语言从左到右）→ 操作栏（从左到右）；非缺模型状态没有「打开设置」
    let expected = [
        "engine-Local",
        "engine-Openai",
        "language-auto",
        "language-zh-Hans",
        "language-zh-Hant",
        "language-en",
        "language-ja",
        "copy",
        "close",
    ];
    // 走满两圈：第二圈应完全重复，证明末尾回到第一个控件而不是停住
    assert_eq!(&visited[..9], expected, "Tab 顺序应与视觉顺序一致");
    assert_eq!(&visited[9..], expected, "Tab 应从末尾回到第一个控件");
    assert!(
        !visited.iter().any(|id| id == &"engine-Manga".to_string()),
        "未接线的引擎（Manga-OCR）不应是 Tab 停靠点：{visited:?}"
    );

    // Shift+Tab 从「复制」倒退到语言行的最后一项
    wcx.update(|window, cx| window.focus(&w.read(cx).focus.action[1].clone()));
    wcx.simulate_keystrokes("shift-tab");
    assert_eq!(focused_id(wcx), Some("language-ja"), "Shift+Tab 应倒退");
}

/// 缺模型时三个操作按钮按视觉顺序参与 Tab，而不是只按编号公式推断。
#[gpui::test]
fn ocr_result_missing_models_action_buttons_follow_visual_tab_order(cx: &mut TestAppContext) {
    use ipaste_ocr::types::OcrError;
    let (w, wcx) = cx.add_window_view(OcrResultWindow::new);
    wcx.simulate_resize(size(px(640.), px(520.)));
    wcx.run_until_parked();
    wcx.update(|window, cx| {
        w.update(cx, |w, cx| {
            w.start_for_screenshot(vec![1, 2, 3], cx);
            let generation = w.state.generation;
            let mut result = ocr_completed(generation, "");
            result.error = Some(OcrError::ModelNotInstalled);
            w.dispatch(OcrUiEvent::RecognitionCompleted(result), cx);
            w.focus_root(window);
        });
    });

    let mut visited = Vec::new();
    for _ in 0..10 {
        wcx.simulate_keystrokes("tab");
        let id = wcx.update(|window, cx| w.read(cx).focused_control_id(window, cx));
        visited.push(id);
    }
    assert_eq!(
        &visited[..],
        &[
            Some("engine-Local"),
            Some("engine-Openai"),
            Some("language-auto"),
            Some("language-zh-Hans"),
            Some("language-zh-Hant"),
            Some("language-en"),
            Some("language-ja"),
            Some("open-settings"),
            Some("retry"),
            Some("close"),
        ]
    );
    wcx.simulate_keystrokes("tab");
    assert_eq!(
        wcx.update(|window, cx| w.read(cx).focused_control_id(window, cx)),
        Some("engine-Local"),
        "末尾应回到第一个控件"
    );
}

/// Task 9 修复 3：键盘激活已聚焦的「关闭」等同点击——关闭窗口并置位在途取消标志。
#[gpui::test]
fn ocr_result_selectors_fit_inside_the_header(cx: &mut TestAppContext) {
    let (_view, wcx) = cx.add_window_view(OcrResultWindow::new);
    for width in [640., 360., 320.] {
        wcx.simulate_resize(size(px(width), px(460.)));
        redraw(wcx);
        let header = wcx.debug_bounds("ocr-result-title-row").unwrap();
        let controls = [
            "ocr-engine-Local",
            "ocr-engine-Manga",
            "ocr-engine-Openai",
            "language-auto",
            "language-zh-Hans",
            "language-zh-Hant",
            "language-en",
            "language-ja",
        ];
        let bounds = controls.map(|name| {
            wcx.debug_bounds(name)
                .unwrap_or_else(|| panic!("missing {name}"))
        });
        for (i, rect) in bounds.iter().enumerate() {
            assert!(
                rect.left() >= header.left()
                    && rect.right() <= header.right()
                    && rect.bottom() <= header.bottom(),
                "{width} {} out of bounds: {rect:?} in {header:?}",
                controls[i]
            );
            for (j, other) in bounds[..i].iter().enumerate() {
                assert!(
                    !rect.intersects(other),
                    "{width} {} overlaps {}: {rect:?} {other:?}",
                    controls[i],
                    controls[j]
                );
            }
        }
    }
}

#[gpui::test]
fn ocr_keyboard_cancel_and_retry_keep_the_image_and_ignore_stale_results(cx: &mut TestAppContext) {
    let (w, wcx) = cx.add_window_view(OcrResultWindow::new);
    wcx.simulate_resize(size(px(360.), px(460.)));
    wcx.update(|window, cx| {
        w.update(cx, |w, cx| {
            w.start_for_viewer(vec![1], "viewer".into(), OcrLanguage::Ja, cx);
            w.start_for_screenshot_with_id(vec![2], "shot".into(), cx);
            assert!(w.state.auto_copy_on_complete);
            window.focus(&w.focus.action[1]);
        })
    });
    wcx.run_until_parked();
    let (generation, flag) = wcx.read(|app| {
        let view = w.read(app);
        (view.state.generation, view.in_flight_cancel().unwrap())
    });
    assert!(wcx.debug_bounds("ocr-result-cancel").is_some());
    wcx.simulate_keystrokes("enter");
    wcx.run_until_parked();
    assert!(flag.load(std::sync::atomic::Ordering::Acquire));
    assert!(wcx.read(|app| w.read(app).state.cancelled));
    assert_eq!(
        wcx.update(|window, cx| w.read(cx).focused_control_id(window, cx)),
        Some("retry")
    );
    let retry = wcx.debug_bounds("ocr-result-retry").unwrap();
    let close = wcx.debug_bounds("ocr-result-close").unwrap();
    assert!(retry.left() >= px(0.) && retry.right() <= close.left() && close.right() <= px(360.));
    wcx.simulate_keystrokes("enter");
    wcx.run_until_parked();
    wcx.update(|_, cx| {
        w.update(cx, |w, cx| {
            assert!(w.state.recognizing && !w.state.cancelled);
            assert_eq!(w.state.item_id.as_deref(), Some("shot"));
            let next = w.state.generation;
            assert!(next > generation);
            assert!(w
                .dispatch(
                    OcrUiEvent::RecognitionCompleted(ocr_completed(generation, "late")),
                    cx
                )
                .is_empty());
            assert!(w.state.recognizing && w.state.text.is_empty());
            assert_eq!(
                w.dispatch(
                    OcrUiEvent::RecognitionCompleted(ocr_completed(next, "current")),
                    cx
                ),
                vec![ipaste_gpui::ocr_state::OcrUiEffect::WriteClipboard(
                    "current".into()
                )]
            );
        })
    });
    wcx.run_until_parked();
    assert!(wcx.debug_bounds("ocr-result-copy").is_some());
}

#[gpui::test]
fn keyboard_activation_of_focused_close_cancels_recognition(cx: &mut TestAppContext) {
    let (w, wcx) = cx.add_window_view(OcrResultWindow::new);
    wcx.simulate_resize(size(px(640.), px(520.)));
    wcx.update(|window, cx| w.update(cx, |w, _cx| w.focus_root(window)));
    wcx.update(|_window, cx| w.update(cx, |w, cx| w.start_for_screenshot(vec![1, 2, 3], cx)));
    let flag = wcx
        .read(|app| w.read(app).in_flight_cancel())
        .expect("在途识别");
    // 只用 Tab 走到「关闭」（不直接设置焦点），证明键盘可达
    for _ in 0..12 {
        wcx.simulate_keystrokes("tab");
        let focused = wcx.update(|window, cx| w.read(cx).focused_control_id(window, cx));
        if focused == Some("close") {
            break;
        }
    }
    let focused = wcx.update(|window, cx| w.read(cx).focused_control_id(window, cx));
    assert_eq!(focused, Some("close"));
    wcx.simulate_keystrokes("enter");
    wcx.run_until_parked();
    assert!(
        flag.load(std::sync::atomic::Ordering::SeqCst),
        "回车应触发关闭"
    );
    assert!(!wcx.read(|app| w.read(app).state.window_open));
}

/// Task 9 修复 3：空格同样激活已聚焦的控件；聚焦的语言选项触发切换并取消在途识别。
#[gpui::test]
fn keyboard_activation_with_space_selects_language(cx: &mut TestAppContext) {
    let (w, wcx) = cx.add_window_view(OcrResultWindow::new);
    wcx.simulate_resize(size(px(640.), px(520.)));
    wcx.run_until_parked();
    wcx.update(|window, cx| w.update(cx, |w, _cx| w.focus_root(window)));
    wcx.update(|_window, cx| w.update(cx, |w, cx| w.start_for_screenshot(vec![1, 2, 3], cx)));
    let flag = wcx
        .read(|app| w.read(app).in_flight_cancel())
        .expect("在途识别");

    // 停靠点顺序：本地引擎 → OpenAI → 自动 → zh-Hans
    wcx.simulate_keystrokes("tab tab tab tab");
    let focused = wcx.update(|window, cx| w.read(cx).focused_control_id(window, cx));
    assert_eq!(
        focused,
        Some("language-zh-Hans"),
        "第四个 Tab 停靠点是 zh-Hans"
    );
    wcx.simulate_keystrokes("space");
    wcx.run_until_parked();
    assert!(
        flag.load(std::sync::atomic::Ordering::SeqCst),
        "切换语言应先取消在途识别"
    );
    assert_eq!(
        wcx.read(|app| w.read(app).state.selected_language),
        OcrLanguage::ZhHans
    );
}

/// 注入的模型卡片状态在 `debug_bounds` 中可见；删除按钮点击一次只进入确认态，
/// 第二次点击才派发删除效果；Escape 取消确认。
#[gpui::test]
fn settings_ocr_section_shows_model_card(cx: &mut TestAppContext) {
    use ipaste_gpui::views::settings::ocr::{ModelInstallState, OcrAction};
    use ipaste_ocr::installer::source::OcrModelStatus;

    let status = |installed: bool| OcrModelStatus {
        mode: ipaste_core::model::OcrMode::Fast,
        installed,
        engine_version: if installed {
            Some("2.1.0".into())
        } else {
            None
        },
        downloaded_bytes: if installed { 100 } else { 0 },
        total_bytes: if installed { 100 } else { 0 },
        missing_files: Vec::new(),
    };

    let (settings, scx) = cx.add_window_view(SettingsWindow::new);
    scx.update(|_window, cx| {
        settings.update(cx, |win, cx| {
            win.select_section(SettingsSection::Ocr, cx);
            win.set_model_install_state(ModelInstallState::Ready(status(false)), cx);
        });
    });
    scx.run_until_parked();
    scx.simulate_resize(size(px(900.), px(720.)));
    scx.run_until_parked();

    assert!(
        scx.debug_bounds("ocr-model-install").is_some(),
        "未安装状态也要渲染模型卡片"
    );
    assert!(scx.debug_bounds("ocr-model-install-download").is_some());

    // 点击「下载」：Ready{installed:false} + InstallRequested → 进入 Installing
    let dl = scx
        .debug_bounds("ocr-model-install-download")
        .expect("下载按钮");
    let center = point(
        dl.origin.x + dl.size.width / 2.0,
        dl.origin.y + dl.size.height / 2.0,
    );
    scx.simulate_click(center, Modifiers::default());
    scx.run_until_parked();
    assert!(
        matches!(
            scx.read(|app| settings.read(app).model_install_state.clone()),
            ModelInstallState::Installing { .. }
        ),
        "未安装时点击应开始安装（无命令层时停留在安装中，不影响渲染契约）"
    );

    // 已安装态：删除一次进入确认，二次点击不直接生效，Escape 取消
    scx.update(|_window, cx| {
        settings.update(cx, |win, cx| {
            win.set_model_install_state(ModelInstallState::Ready(status(true)), cx);
        });
    });
    scx.run_until_parked();
    scx.simulate_resize(size(px(900.), px(721.)));
    scx.run_until_parked();
    let del = scx
        .debug_bounds("ocr-model-install-delete")
        .expect("删除按钮");
    let del_center = point(
        del.origin.x + del.size.width / 2.0,
        del.origin.y + del.size.height / 2.0,
    );
    scx.simulate_click(del_center, Modifiers::default());
    scx.run_until_parked();
    assert_eq!(
        scx.read(|app| settings.read(app).model_install_state.clone()),
        ModelInstallState::ConfirmRemove,
        "第一次删除只进入确认态"
    );
    let esc_ev = gpui::KeyDownEvent {
        keystroke: gpui::Keystroke {
            modifiers: Modifiers::default(),
            key: "escape".into(),
            key_char: None,
        },
        is_held: false,
    };
    scx.update(|window, cx| {
        settings.update(cx, |win, cx| {
            win.handle_key_down(&esc_ev, window, cx);
        });
    });
    scx.run_until_parked();
    assert_eq!(
        scx.read(|app| settings.read(app).model_install_state.clone()),
        ModelInstallState::Ready(status(true)),
        "Escape 应取消删除确认"
    );

    // 直接经动作入口验证二次确认链路（不依赖后台任务）
    scx.update(|window, cx| {
        settings.update(cx, |win, cx| {
            win.handle_ocr_action(OcrAction::RemoveModels, window, cx);
            assert_eq!(win.model_install_state, ModelInstallState::ConfirmRemove);
            win.handle_ocr_action(OcrAction::RemoveModels, window, cx);
            // 删除尚未完成时不接受第三次请求。
            assert_eq!(win.model_install_state, ModelInstallState::Removing);
            win.handle_ocr_action(OcrAction::RemoveModels, window, cx);
            assert_eq!(win.model_install_state, ModelInstallState::Removing);
            win.set_model_install_state(ModelInstallState::Ready(status(true)), cx);
        });
    });
}

#[gpui::test]
fn switching_category_must_not_delete_old_selection(cx: &mut TestAppContext) {
    use ipaste_gpui::keyboard::PanelCommand as Cmd;

    let dir = tempfile::tempdir().unwrap();
    let app = ipaste_gpui::app::start_preview_context(dir.path().to_owned()).unwrap();
    let commands = app.commands();
    commands.seed_demo_if_empty().recv().unwrap();
    let (view, vcx) =
        cx.add_window_view(|w, cx| MainPanelWindow::new(Some(commands.clone()), w, cx));
    wait_for_condition(vcx, |v| {
        v.read(|app| view.read(app).state.categories.len() == 2)
    });
    let categories = vcx.read(|app| view.read(app).state.categories.clone());
    let read_items = |i: usize| {
        commands
            .list_category_items(categories[i].id.clone())
            .recv()
            .unwrap()
    };
    let before = (read_items(0), read_items(1));
    assert_eq!((before.0.len(), before.1.len()), (1, 1));
    let select = |index| PanelEvent::Command(Cmd::SelectCategoryIndex { index });
    vcx.update(|w, cx| {
        view.update(cx, |p, cx| p.dispatch_and_run(select(1), w, cx));
    });
    wait_for_condition(vcx, |v| {
        v.read(|app| view.read(app).state.selected_id.as_ref() == Some(&before.0[0].id))
    });
    vcx.update(|w, cx| {
        view.update(cx, |p, cx| {
            p.dispatch_and_run(select(2), w, cx);
            assert!(p.state.loading);
            p.dispatch_and_run(PanelEvent::Command(Cmd::Delete), w, cx);
        });
    });
    assert_eq!((read_items(0), read_items(1)), before);
    // Switch straight back to A before the result for B reaches the window.
    vcx.update(|w, cx| {
        view.update(cx, |p, cx| {
            p.dispatch_and_run(select(1), w, cx);
            for cmd in [Cmd::Delete, Cmd::Copy, Cmd::Activate, Cmd::OpenViewer] {
                assert!(p.dispatch(PanelEvent::Command(cmd), cx).is_empty());
            }
        })
    });
    wait_for_condition(vcx, |v| v.read(|app| !view.read(app).state.loading));
    assert_eq!(
        vcx.read(|a| view.read(a).state.selected_id.clone()),
        Some(before.0[0].id.clone())
    );
    vcx.update(|w, cx| {
        view.update(cx, |p, cx| {
            p.dispatch_and_run(PanelEvent::Command(Cmd::Delete), w, cx)
        });
    });
    wait_for_condition(vcx, |v| v.read(|a| view.read(a).state.row_count() == 0));
    assert!(read_items(0).is_empty());
    assert_eq!(read_items(1), before.1);
    assert_eq!(
        commands
            .get_item(
                before.0[0].clip_snapshot_id.clone(),
                CollectionKind::History
            )
            .recv()
            .unwrap()
            .unwrap()
            .text,
        before.0[0].text
    );
    app.shutdown();
}

#[gpui::test]
fn saving_before_load_must_preserve_text(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let app = ipaste_gpui::app::start_preview_context(dir.path().to_owned()).unwrap();
    let commands = app.commands();
    commands.seed_demo_if_empty().recv().unwrap();
    let item = commands
        .snapshot()
        .recv()
        .unwrap()
        .page
        .clips
        .into_iter()
        .find(|c| c.clip_type == "text" && !c.text.is_empty())
        .unwrap();
    let (view, vcx) = cx.add_window_view(|w, cx| {
        ClipViewerWindow::new_with_commands(Some(commands.clone()), w, cx)
    });
    vcx.update(|_, cx| {
        view.update(cx, |v, cx| {
            v.dispatch(
                ViewerEvent::Open(ViewerHandoff {
                    item_id: item.id.clone(),
                    collection: CollectionKind::History,
                    original_history_id: Some(item.id.clone()),
                    request_id: 1,
                }),
                cx,
            );
            assert!(v.state.loading);
        });
    });
    vcx.simulate_keystrokes("ctrl-s");
    vcx.run_until_parked();
    let after = commands
        .get_item(item.id.clone(), CollectionKind::History)
        .recv()
        .unwrap()
        .unwrap();
    app.shutdown();
    assert_eq!(after, item);
}

#[gpui::test]
fn category_search_and_fallback_keep_snapshot_identity(cx: &mut TestAppContext) {
    use ipaste_gpui::keyboard::PanelCommand as Cmd;
    use ipaste_gpui::main_panel_state::{PanelCollection, PanelEffect};

    let dir = tempfile::tempdir().unwrap();
    let app = ipaste_gpui::app::start_preview_context(dir.path().to_owned()).unwrap();
    let commands = app.commands();
    commands.seed_demo_if_empty().recv().unwrap();
    let snapshot = commands.snapshot().recv().unwrap();
    let cat = snapshot.categories[0].id.clone();
    let saved = commands
        .list_category_items(cat.clone())
        .recv()
        .unwrap()
        .pop()
        .unwrap();
    let term = saved.text.clone();
    assert!(commands
        .delete_clip(saved.clip_snapshot_id.clone())
        .recv()
        .unwrap());
    let shared = commands.sync().unwrap();
    shared.set_append_copy(true);
    let (view, vcx) =
        cx.add_window_view(|w, cx| MainPanelWindow::new(Some(commands.clone()), w, cx));
    wait_for_condition(vcx, |v| v.read(|app| !view.read(app).state.loading));
    assert!(vcx.read(|app| view.read(app).state.is_append_copy_enabled));
    let run = |vcx: &mut gpui::VisualTestContext, ev| {
        vcx.update(|w, cx| view.update(cx, |p, cx| p.dispatch_and_run(ev, w, cx)));
        wait_for_condition(vcx, |v| v.read(|app| !view.read(app).state.loading));
    };
    run(
        vcx,
        PanelEvent::Command(Cmd::SelectCategoryIndex { index: 1 }),
    );
    run(vcx, PanelEvent::SearchTextChanged("no-such-token".into()));
    assert_eq!(vcx.read(|app| view.read(app).state.row_count()), 0);
    run(vcx, PanelEvent::SearchTextChanged(term));
    assert_eq!(vcx.read(|app| view.read(app).state.row_count()), 1);
    run(
        vcx,
        PanelEvent::Command(Cmd::SelectCategoryIndex { index: 0 }),
    );
    let effects = vcx.update(|_, cx| {
        view.update(cx, |p, cx| {
            p.dispatch(PanelEvent::Command(Cmd::OpenViewer), cx)
        })
    });
    assert_eq!(
        effects,
        vec![PanelEffect::OpenViewer {
            id: saved.id.clone(),
            collection: PanelCollection::Category { id: cat }
        }]
    );
    commands
        .update_clip_content(saved.id, CollectionKind::Category, "fresh".into())
        .recv()
        .unwrap();
    vcx.update(|w, cx| {
        view.update(cx, |p, cx| {
            p.process_events(app.subscribe().drain(), false, None, w, cx)
        })
    });
    wait_for_condition(vcx, |v| v.read(|app| !view.read(app).state.loading));
    assert_eq!(vcx.read(|app| view.read(app).state.row_count()), 0);
    app.shutdown();
}

#[gpui::test]
fn panel_ime_commit_cancel_and_refresh_keep_search_in_sync(cx: &mut TestAppContext) {
    use gpui::{EntityInputHandler, Focusable};
    cx.update(ipaste_gpui::bind_keys);
    let dir = tempfile::tempdir().unwrap();
    let app = ipaste_gpui::app::start_preview_context(dir.path().to_owned()).unwrap();
    let cmds = app.commands();
    cmds.seed_demo_if_empty().recv().unwrap();
    let (panel, vcx) = cx.add_window_view(|w, cx| MainPanelWindow::new(Some(cmds.clone()), w, cx));
    wait_for_condition(vcx, |v| v.read(|app| !panel.read(app).state.loading));
    let input = vcx.read(|a| panel.read(a).search_input.clone());
    let before = cmds.snapshot().recv().unwrap().page;
    vcx.update(|w, cx| {
        w.focus(&input.read(cx).focus_handle(cx));
        input.update(cx, |i, cx| {
            i.replace_and_mark_text_in_range(None, "输入中", None, w, cx)
        });
        panel.update(cx, |p, cx| p.dispatch_and_run(PanelEvent::Refresh, w, cx));
    });
    wait_for_condition(vcx, |v| v.read(|a| !panel.read(a).state.loading));
    assert!(vcx.read(|a| input.read(a).is_composing()));
    vcx.simulate_keystrokes("enter backspace delete");
    vcx.run_until_parked();
    assert!(vcx.read(|a| input.read(a).is_composing()));
    assert_eq!(cmds.snapshot().recv().unwrap().page, before);
    vcx.update(|w, cx| input.update(cx, |i, cx| i.unmark_text(w, cx)));
    vcx.run_until_parked();
    assert_eq!(
        vcx.read(|a| panel.read(a).state.search_text.clone()),
        "输入中"
    );
    vcx.update(|w, cx| {
        input.update(cx, |i, cx| {
            i.replace_and_mark_text_in_range(Some(0..2), "拼音", None, w, cx)
        })
    });
    vcx.simulate_keystrokes("escape");
    vcx.run_until_parked();
    assert_eq!(vcx.read(|a| input.read(a).text().to_owned()), "输入中");
    assert_eq!(
        vcx.read(|a| panel.read(a).state.search_text.clone()),
        "输入中"
    );
    app.shutdown();
}

#[gpui::test]
fn viewer_multiline_edits_save_only_the_snapshot(cx: &mut TestAppContext) {
    use gpui::Focusable;
    cx.update(ipaste_gpui::bind_keys);
    let dir = tempfile::tempdir().unwrap();
    let app = ipaste_gpui::app::start_preview_context(dir.path().to_owned()).unwrap();
    let cmds = app.commands();
    cmds.seed_demo_if_empty().recv().unwrap();
    let category = cmds.snapshot().recv().unwrap().categories[0].id.clone();
    let saved = cmds
        .list_category_items(category)
        .recv()
        .unwrap()
        .pop()
        .unwrap();
    let (view, vcx) =
        cx.add_window_view(|w, cx| ClipViewerWindow::new_with_commands(Some(cmds.clone()), w, cx));
    vcx.update(|w, cx| {
        view.update(cx, |v, cx| {
            v.dispatch(
                ViewerEvent::Open(ViewerHandoff {
                    item_id: saved.id.clone(),
                    collection: CollectionKind::Category,
                    original_history_id: None,
                    request_id: 1,
                }),
                cx,
            );
            let result = cmds
                .get_item(saved.id.clone(), CollectionKind::Category)
                .recv();
            v.dispatch(
                ViewerEvent::ItemLoaded {
                    request_id: 1,
                    result,
                },
                cx,
            );
            w.focus(&v.editor.read(cx).focus_handle(cx));
        })
    });
    vcx.run_until_parked();
    vcx.simulate_keystrokes("enter a b c");
    vcx.run_until_parked();
    use gpui::EntityInputHandler;
    vcx.update(|w, cx| {
        view.read(cx).editor.clone().update(cx, |input, cx| {
            input.replace_and_mark_text_in_range(None, "かな", None, w, cx);
        })
    });
    vcx.simulate_keystrokes("ctrl-s");
    vcx.run_until_parked();
    assert_eq!(
        cmds.get_item(saved.id.clone(), CollectionKind::Category)
            .recv()
            .unwrap()
            .unwrap()
            .text,
        saved.text
    );
    vcx.update(|w, cx| {
        view.read(cx)
            .editor
            .clone()
            .update(cx, |input, cx| input.unmark_text(w, cx))
    });
    vcx.run_until_parked();
    let expected = format!("{}\nabcかな", saved.text);
    assert_eq!(
        vcx.read(|app| view.read(app).state.draft_text.clone()),
        expected
    );
    for width in [420., 720.] {
        vcx.simulate_resize(size(px(width), px(480.)));
        vcx.run_until_parked();
        let save = vcx.debug_bounds("save").expect("编辑后保存按钮应可见");
        let body = vcx.debug_bounds("viewer-text-body").expect("正文区应可见");
        assert!(save.origin.x >= px(0.) && save.origin.x + save.size.width <= px(width));
        assert!(save.origin.y + save.size.height <= body.origin.y);
        assert!(body.size.height > px(0.) && body.origin.y + body.size.height <= px(480.));
    }
    vcx.simulate_keystrokes("ctrl-s");
    wait_for_condition(vcx, |v| v.read(|app| !view.read(app).state.is_dirty));
    assert_eq!(
        cmds.get_item(saved.id, CollectionKind::Category)
            .recv()
            .unwrap()
            .unwrap()
            .text,
        expected
    );
    assert_eq!(
        cmds.get_item(saved.clip_snapshot_id, CollectionKind::History)
            .recv()
            .unwrap()
            .unwrap()
            .text,
        saved.text
    );
    app.shutdown();
}
