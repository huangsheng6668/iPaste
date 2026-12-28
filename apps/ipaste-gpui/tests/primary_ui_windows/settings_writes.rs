use super::{wait_for_condition, SettingsWindow};
use gpui::TestAppContext;
use ipaste_core::model::{OcrMode, OpenaiOcrProfile, PanelLayout};
use ipaste_core::util::MASKED_SECRET_SENTINEL;
use ipaste_gpui::app::start_preview_context;
use ipaste_gpui::views::settings::data::DataAction;
use ipaste_gpui::views::settings::general::GeneralAction;
use ipaste_gpui::views::settings::ocr::OcrAction;
use ipaste_gpui::views::settings::shortcuts::{ShortcutTarget, ShortcutsAction};

#[gpui::test]
fn late_bootstrap_preserves_drafts_and_loads_untouched_settings(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let app = start_preview_context(dir.path().to_owned()).unwrap();
    let commands = app.commands();
    let mut snapshot = commands.snapshot().recv().unwrap();
    snapshot.settings.ocr_mode = OcrMode::Best;
    snapshot.settings.panel_layout = PanelLayout::Side;
    snapshot.ocr_language_preference = Some("ja".into());
    let (settings, win) = cx.add_window_view(SettingsWindow::new);
    win.update(|window, cx| {
        settings.update(cx, |view, cx| {
            view.set_runtime_handles(Some(commands), None);
            view.handle_data_action(DataAction::SetRetentionDays(14), window, cx);
            view.timeout_input
                .update(cx, |input, cx| input.set_text("26", cx));
            view.ocr_name_input
                .update(cx, |input, cx| input.set_text("draft", cx));
            view.apply_snapshot(snapshot, cx);
            assert_eq!(view.settings.retention_days, 14);
            assert_eq!(view.timeout_input.read(cx).text(), "26");
            assert_eq!(view.ocr_name_input.read(cx).text(), "draft");
            assert_eq!(view.ocr_language, "ja");
            assert_eq!(view.settings.ocr_mode, OcrMode::Best);
            assert_eq!(view.settings.panel_layout, PanelLayout::Side);
        })
    });
    app.shutdown();
}

#[gpui::test]
fn saving_a_profile_does_not_erase_newer_edits_or_create_duplicates(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let app = start_preview_context(dir.path().to_owned()).unwrap();
    let commands = app.commands();
    let snapshot = commands.snapshot().recv().unwrap();
    let (settings, win) = cx.add_window_view(SettingsWindow::new);
    win.update(|window, cx| {
        settings.update(cx, |view, cx| {
            view.set_runtime_handles(Some(commands.clone()), None);
            view.apply_snapshot(snapshot, cx);
            view.ocr_name_input
                .update(cx, |input, cx| input.set_text("initial", cx));
            view.ocr_base_url_input.update(cx, |input, cx| {
                input.set_text("https://example.invalid/v1", cx)
            });
            view.ocr_model_input
                .update(cx, |input, cx| input.set_text("test-model", cx));
            view.ocr_api_key_input
                .update(cx, |input, cx| input.set_text("synthetic", cx));
            view.handle_ocr_action(OcrAction::SaveProfile, window, cx);
            view.handle_ocr_action(OcrAction::SaveProfile, window, cx);
            // 新操作可以取代旧提示，但不能让新接口的 ID 和脱敏回执丢失。
            view.handle_ocr_action(OcrAction::SetLanguage("ja".into()), window, cx);
            view.ocr_name_input
                .update(cx, |input, cx| input.set_text("unsaved", cx));
            view.ocr_prompt_rows[0]
                .input
                .update(cx, |input, cx| input.set_text("new draft", cx));
        })
    });
    wait_for_condition(win, |v| {
        v.read(|a| {
            let view = settings.read(a);
            view.selected_ocr_profile_id.is_some() && matches!(view.ocr_feedback, Some((true, _)))
        })
    });
    let stored = commands.settings().recv().unwrap().cloud_ocr;
    assert_eq!(stored.openai_profiles.len(), 1);
    assert_eq!(stored.openai_profiles[0].name, "initial");
    win.read(|a| {
        let view = settings.read(a);
        assert_eq!(view.ocr_language, "ja");
        assert_eq!(view.ocr_name_input.read(a).text(), "unsaved");
        assert_eq!(view.ocr_prompt_rows[0].input.read(a).text(), "new draft");
        assert_eq!(
            view.ocr_api_key_input.read(a).text(),
            MASKED_SECRET_SENTINEL
        );
    });
    app.shutdown();
}

#[gpui::test]
fn saving_prompts_while_typing_preserves_the_unsaved_revision(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let app = start_preview_context(dir.path().to_owned()).unwrap();
    let commands = app.commands();
    let snapshot = commands.snapshot().recv().unwrap();
    let (settings, win) = cx.add_window_view(SettingsWindow::new);
    win.update(|window, cx| {
        settings.update(cx, |view, cx| {
            view.set_runtime_handles(Some(commands.clone()), None);
            view.apply_snapshot(snapshot, cx);
            let input = view.ocr_prompt_rows[0].input.clone();
            input.update(cx, |input, cx| input.set_text("submitted", cx));
            view.handle_ocr_action(OcrAction::SavePrompts, window, cx);
            input.update(cx, |input, cx| input.set_text("continued typing", cx));
        })
    });
    wait_for_condition(win, |v| v.read(|a| settings.read(a).ocr_feedback.is_some()));
    assert_eq!(
        commands.settings().recv().unwrap().cloud_ocr.custom_prompts[0].content,
        "submitted"
    );
    win.read(|a| {
        let view = settings.read(a);
        assert_eq!(
            view.ocr_prompt_rows[0].input.read(a).text(),
            "continued typing"
        );
        assert_eq!(
            view.settings.cloud_ocr.custom_prompts[0].content,
            "submitted"
        );
    });
    app.shutdown();
}

#[gpui::test]
fn saving_one_shortcut_preserves_the_other_draft(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let app = start_preview_context(dir.path().to_owned()).unwrap();
    let commands = app.commands();
    let snapshot = commands.snapshot().recv().unwrap();
    let (settings, win) = cx.add_window_view(SettingsWindow::new);
    win.update(|window, cx| {
        settings.update(cx, |view, cx| {
            view.set_runtime_handles(Some(commands), None);
            view.apply_snapshot(snapshot, cx);
            view.panel_shortcut_draft = "CommandOrControl+Alt+J".into();
            view.ocr_shortcut_draft = "CommandOrControl+Alt+U".into();
            view.handle_shortcuts_action(ShortcutsAction::Save(ShortcutTarget::Panel), window, cx);
        })
    });
    wait_for_condition(win, |v| {
        v.read(|a| settings.read(a).shortcuts_feedback.is_some())
    });
    win.read(|a| {
        let view = settings.read(a);
        assert_eq!(view.settings.shortcut, "CommandOrControl+Alt+J");
        assert_eq!(view.ocr_shortcut_draft, "CommandOrControl+Alt+U");
    });
    app.shutdown();
}
#[gpui::test]
fn rejected_writes_restore_each_setting_and_keep_unrelated_drafts(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let app = start_preview_context(dir.path().to_owned()).unwrap();
    let commands = app.commands();
    let mut snapshot = commands.snapshot().recv().unwrap();
    snapshot.settings.panel_layout = PanelLayout::Top;
    snapshot.settings.ocr_mode = OcrMode::Fast;
    snapshot.ocr_language_preference = Some("en".into());
    // 停止接收命令，确定性地触发真实的错误回执。
    app.shutdown();
    let (settings, win) = cx.add_window_view(SettingsWindow::new);
    win.update(|window, cx| {
        settings.update(cx, |view, cx| {
            view.set_runtime_handles(Some(commands), None);
            view.apply_snapshot(snapshot, cx);
            view.ocr_name_input
                .update(cx, |input, cx| input.set_text("draft", cx));
            view.handle_general_action(GeneralAction::SetLayout(PanelLayout::Side), cx);
            view.handle_ocr_action(OcrAction::SetMode(OcrMode::Best), window, cx);
            view.handle_ocr_action(OcrAction::SetLanguage("ja".into()), window, cx);
            assert_eq!(view.settings.panel_layout, PanelLayout::Side);
            assert_eq!(view.settings.ocr_mode, OcrMode::Best);
            assert_eq!(view.ocr_language, "ja");
        })
    });
    wait_for_condition(win, |v| {
        v.read(|a| {
            let view = settings.read(a);
            matches!(view.general_feedback, Some((false, _)))
                && matches!(view.ocr_feedback, Some((false, _)))
                && view.settings.ocr_mode == OcrMode::Fast
        })
    });
    win.read(|a| {
        let view = settings.read(a);
        assert_eq!(view.settings.panel_layout, PanelLayout::Top);
        assert_eq!(view.ocr_language, "en");
        assert_eq!(view.ocr_name_input.read(a).text(), "draft");
    });
}
#[gpui::test]
fn untouched_empty_key_is_preserved_but_an_explicit_clear_is_saved(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let app = start_preview_context(dir.path().to_owned()).unwrap();
    let commands = app.commands();
    commands
        .save_openai_ocr_profile(
            OpenaiOcrProfile {
                id: String::new(),
                name: "original".into(),
                base_url: "https://example.invalid/v1".into(),
                model: "vision-model".into(),
                api_key: "synthetic".into(),
                has_api_key: false,
            },
            None,
        )
        .recv()
        .unwrap();
    let mut snapshot = commands.snapshot().recv().unwrap();
    let profile = &mut snapshot.settings.cloud_ocr.openai_profiles[0];
    assert!(profile.has_api_key);
    // 模拟加载时凭据库暂时无法读取，保存时恢复。
    profile.api_key.clear();
    profile.has_api_key = false;
    let (settings, win) = cx.add_window_view(SettingsWindow::new);
    win.update(|window, cx| {
        settings.update(cx, |view, cx| {
            view.set_runtime_handles(Some(commands.clone()), None);
            view.apply_snapshot(snapshot, cx);
            assert_eq!(view.ocr_api_key_input.read(cx).text(), "");
            view.ocr_name_input
                .update(cx, |input, cx| input.set_text("renamed", cx));
            view.handle_ocr_action(OcrAction::SaveProfile, window, cx);
        })
    });
    wait_for_condition(win, |v| v.read(|a| settings.read(a).ocr_feedback.is_some()));
    let saved = commands.settings().recv().unwrap().cloud_ocr;
    assert_eq!(saved.openai_profiles[0].name, "renamed");
    assert!(saved.openai_profiles[0].has_api_key);
    win.update(|window, cx| {
        settings.update(cx, |view, cx| {
            assert_eq!(
                view.ocr_api_key_input.read(cx).text(),
                MASKED_SECRET_SENTINEL
            );
            view.ocr_api_key_input
                .update(cx, |input, cx| input.set_text("", cx));
            view.handle_ocr_action(OcrAction::SaveProfile, window, cx);
            view.ocr_api_key_input
                .update(cx, |input, cx| input.set_text("new draft", cx));
        })
    });
    wait_for_condition(win, |v| v.read(|a| settings.read(a).ocr_feedback.is_some()));
    assert!(
        !commands
            .settings()
            .recv()
            .unwrap()
            .cloud_ocr
            .openai_profiles[0]
            .has_api_key
    );
    win.read(|a| {
        assert_eq!(
            settings.read(a).ocr_api_key_input.read(a).text(),
            "new draft"
        )
    });
    app.shutdown();
}
