use super::{redraw, wait_for_condition, OcrResultWindow, SettingsSection, SettingsWindow};
use gpui::{px, size, Modifiers, TestAppContext, VisualTestContext};
use ipaste_core::model::{OcrMode, SettingsPatch};
use ipaste_gpui::app::{open_settings_window_at, start_preview_context};
use ipaste_gpui::views::settings::ocr::{ModelInstallState as State, OcrAction};
use ipaste_ocr::installer::source::OcrModelStatus;
use std::sync::atomic::Ordering;

fn installed(mode: OcrMode) -> State {
    State::Ready(OcrModelStatus {
        mode,
        installed: true,
        engine_version: Some("2.0.0".to_string()),
        downloaded_bytes: 10,
        total_bytes: 10,
        missing_files: vec![],
    })
}

#[gpui::test]
fn opening_ocr_before_bootstrap_and_switching_modes_uses_latest_status(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let app = start_preview_context(dir.path().to_owned()).unwrap();
    let commands = app.commands();
    commands
        .update_settings(SettingsPatch {
            ocr_mode: Some(OcrMode::Best),
            ..Default::default()
        })
        .recv()
        .unwrap();
    let settings = cx
        .update(|cx| {
            open_settings_window_at(cx, Some(commands.clone()), None, SettingsSection::Ocr)
        })
        .unwrap();
    let mut win = VisualTestContext::from_window(settings.into(), cx);
    let ready = |win: &mut VisualTestContext, mode| {
        wait_for_condition(win, |v| {
            v.read(|a| {
                let view = settings.read(a).unwrap();
                let State::Ready(status) = &view.model_install_state else {
                    return false;
                };
                view.bootstrap_loaded
                    && view.settings.ocr_mode == mode
                    && status.mode == mode
                    && !status.installed
            })
        });
    };
    ready(&mut win, OcrMode::Best);
    settings
        .update(cx, |view, window, cx| {
            for mode in [OcrMode::Fast, OcrMode::Best, OcrMode::Fast] {
                view.handle_ocr_action(OcrAction::SetMode(mode), window, cx);
                assert_eq!(view.model_install_state, State::Loading);
                view.select_section(SettingsSection::Ocr, cx);
            }
        })
        .unwrap();
    ready(&mut win, OcrMode::Fast);
    assert_eq!(commands.settings().recv().unwrap().ocr_mode, OcrMode::Fast);
    settings
        .update(cx, |_, window, _| window.remove_window())
        .unwrap();
    app.shutdown();
}

#[gpui::test]
fn delete_confirmation_does_not_follow_precision_or_section_changes(cx: &mut TestAppContext) {
    let (settings, win) = cx.add_window_view(SettingsWindow::new);
    win.update(|window, cx| {
        settings.update(cx, |view, cx| {
            view.select_section(SettingsSection::Ocr, cx);
            view.set_model_install_state(installed(OcrMode::Fast), cx);
            view.handle_ocr_action(OcrAction::RemoveModels, window, cx);
            assert_eq!(view.model_install_state, State::ConfirmRemove);
            view.select_section(SettingsSection::General, cx);
            view.select_section(SettingsSection::Ocr, cx);
            assert_eq!(view.model_install_state, installed(OcrMode::Fast));
            view.handle_ocr_action(OcrAction::RemoveModels, window, cx);
            view.handle_ocr_action(OcrAction::SetMode(OcrMode::Best), window, cx);
            view.handle_ocr_action(OcrAction::RemoveModels, window, cx);
            assert_eq!(view.model_install_state, State::Unknown);
            view.set_model_install_state(installed(OcrMode::Best), cx);
            view.handle_ocr_action(OcrAction::RemoveModels, window, cx);
            assert_eq!(view.model_install_state, State::ConfirmRemove);
        })
    });
    redraw(win);
    win.simulate_keystrokes("escape");
    assert_eq!(
        win.read(|a| settings.read(a).model_install_state.clone()),
        installed(OcrMode::Best)
    );
}

#[gpui::test]
fn redownload_and_cancel_buttons_dispatch_distinct_actions(cx: &mut TestAppContext) {
    // 无命令层，只检查实际控件派发，不发起网络请求。
    let (settings, win) = cx.add_window_view(SettingsWindow::new);
    win.update(|_, cx| {
        settings.update(cx, |view, cx| {
            view.select_section(SettingsSection::Ocr, cx);
            view.set_model_install_state(installed(OcrMode::Fast), cx);
        })
    });
    win.simulate_resize(size(px(900.), px(720.)));
    let click = |win: &mut VisualTestContext| {
        redraw(win);
        let button = win.debug_bounds("ocr-model-install-download").unwrap();
        win.simulate_click(button.center(), Modifiers::default());
        win.run_until_parked();
        win.read(|a| settings.read(a).model_install_state.clone())
    };
    assert!(matches!(click(win), State::Installing { .. }));
    assert_eq!(click(win), State::Cancelling);
    assert_eq!(click(win), State::Cancelling);
}

#[gpui::test]
fn confirmed_removal_only_changes_the_selected_model_on_disk(cx: &mut TestAppContext) {
    use ipaste_ocr::engine::paths::PADDLE_CHARSET_FILE;
    use ipaste_ocr::installer::manifest::{ModelManifest, ModelManifestFile};
    use ipaste_ocr::installer::sha256_hex;
    use ipaste_ocr::installer::source::PADDLE_TARGET;
    use std::fs;

    let dir = tempfile::tempdir().unwrap();
    let app = start_preview_context(dir.path().to_owned()).unwrap();
    let root = &app.paths().ocr_dir;
    assert!(root.starts_with(dir.path()));
    let commands = app.commands();
    for mode in ["fast", "best"] {
        let folder = root.join("paddle").join(mode);
        fs::create_dir_all(&folder).unwrap();
        let files = [
            ("det-model", "det.mnn"),
            ("rec-model", "rec.mnn"),
            ("charset", PADDLE_CHARSET_FILE),
        ]
        .into_iter()
        .map(|(role, name)| {
            let data = format!("{role}-{mode}");
            fs::write(folder.join(name), &data).unwrap();
            ModelManifestFile {
                name: name.into(),
                relative_path: format!("paddle/{mode}/{name}"),
                role: role.into(),
                size: data.len() as u64,
                sha256: sha256_hex(data.as_bytes()),
                archive: None,
            }
        })
        .collect();
        let manifest = ModelManifest {
            engine: "paddle".into(),
            version: "2.0.0".into(),
            target: PADDLE_TARGET.into(),
            base_url: "https://example.invalid/".into(),
            files,
        };
        fs::write(
            folder.join("manifest.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
    }
    let (settings, win) = cx.add_window_view(SettingsWindow::new);
    win.update(|_, cx| {
        settings.update(cx, |view, cx| {
            view.set_runtime_handles(Some(commands.clone()), None);
            view.select_section(SettingsSection::Ocr, cx);
        })
    });
    let ready = |win: &mut VisualTestContext, mode, installed| {
        wait_for_condition(win, |v| {
            v.read(|a| {
                let State::Ready(status) = &settings.read(a).model_install_state else {
                    return false;
                };
                status.mode == mode && status.installed == installed
            })
        });
    };
    ready(win, OcrMode::Fast, true);
    win.update(|window, cx| {
        settings.update(cx, |view, cx| {
            view.handle_ocr_action(OcrAction::RemoveModels, window, cx);
            assert_eq!(view.model_install_state, State::ConfirmRemove);
            view.handle_ocr_action(OcrAction::SetMode(OcrMode::Best), window, cx);
        })
    });
    ready(win, OcrMode::Best, true);
    win.update(|window, cx| {
        settings.update(cx, |view, cx| {
            view.handle_ocr_action(OcrAction::RemoveModels, window, cx);
            assert_eq!(view.model_install_state, State::ConfirmRemove);
            view.handle_ocr_action(OcrAction::RemoveModels, window, cx);
            assert_eq!(view.model_install_state, State::Removing);
        })
    });
    ready(win, OcrMode::Best, false);
    assert!(!root.join("paddle/best").exists());
    assert!(
        commands
            .ocr_model_status(OcrMode::Fast)
            .recv()
            .unwrap()
            .installed
    );
    assert_eq!(
        fs::read(root.join("paddle/fast/det.mnn")).unwrap(),
        b"det-model-fast"
    );
    app.shutdown();
}

#[gpui::test]
fn programmatic_result_window_close_cancels_each_pending_recognition(cx: &mut TestAppContext) {
    for _ in 0..12 {
        let (view, win) = cx.add_window_view(OcrResultWindow::new);
        let cancel = win.update(|_, cx| {
            view.update(cx, |view, cx| {
                view.start_for_screenshot(vec![1, 2, 3], cx);
                view.in_flight_cancel().unwrap()
            })
        });
        let weak = view.downgrade();
        drop(view);
        assert!(!cancel.load(Ordering::SeqCst));
        win.update(|window, _| window.remove_window());
        win.run_until_parked();
        assert!(weak.upgrade().is_none());
        assert!(cancel.load(Ordering::SeqCst));
    }
}
