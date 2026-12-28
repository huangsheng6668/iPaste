use super::{
    wait_for_condition, MainPanelWindow, SettingsSection, SettingsWindow, UpdateDialogWindow,
};
use gpui::{TestAppContext, VisualTestContext};
use ipaste_core::model::{PanelOpenBehavior, SettingsPatch};
use ipaste_core::store::categories::CategoryChange;
use ipaste_gpui::app::{
    open_lan_sync_window, open_settings_window, open_settings_window_at, open_update_dialog_window,
    start_preview_context, toggle_main_panel, LaunchOptions,
};
use ipaste_gpui::main_panel_state::PanelCollection;
use ipaste_gpui::views::settings::shortcuts::{ShortcutTarget, ShortcutsAction};
use ipaste_gpui::windows::lan_sync::LanSyncWindow;

#[gpui::test]
fn reactivation_keeps_the_query_and_only_a_foreground_toggle_hides(cx: &mut TestAppContext) {
    cx.update(ipaste_gpui::bind_keys);
    let dir = tempfile::tempdir().unwrap();
    let app = start_preview_context(dir.path().to_owned()).unwrap();
    let commands = app.commands();
    let toggle = |cx: &mut TestAppContext, current| {
        cx.update(|cx| toggle_main_panel(cx, current, &commands, None, &LaunchOptions::default()))
    };
    let first = toggle(cx, None).unwrap();
    let mut vcx = VisualTestContext::from_window(first.into(), cx);
    vcx.simulate_input("保留查询");
    cx.update(open_settings_window);
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| first.is_active(cx)), Some(false));
    let again = toggle(cx, Some(first)).expect("inactive panel should return to the front");
    cx.run_until_parked();
    assert_eq!(first.window_id(), again.window_id());
    assert_eq!(cx.update(|cx| first.is_active(cx)), Some(true));
    vcx.simulate_input("内容");
    assert_eq!(
        cx.update(|cx| first.read(cx).unwrap().state.search_text.clone()),
        "保留查询内容"
    );
    assert!(toggle(cx, Some(again)).is_none());
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| first.is_active(cx)), None);
    let next = toggle(cx, Some(first)).expect("stale handles must not swallow the next toggle");
    assert_ne!(first.window_id(), next.window_id());
}

#[gpui::test]
fn tool_windows_reuse_drafts_and_cancel_shortcut_recording_on_blur(cx: &mut TestAppContext) {
    let settings = cx
        .update(|cx| open_settings_window_at(cx, None, None, SettingsSection::Shortcuts))
        .unwrap();
    settings
        .update(cx, |view, window, _| {
            window.activate_window();
            view.panel_shortcut_draft = "Control+Shift+K".into();
        })
        .unwrap();
    cx.run_until_parked();
    settings
        .update(cx, |view, window, cx| {
            view.handle_shortcuts_action(
                ShortcutsAction::StartRecording(ShortcutTarget::Panel),
                window,
                cx,
            );
        })
        .unwrap();
    assert!(cx.update(|cx| settings.read(cx).unwrap().recording_target.is_some()));
    cx.update(open_update_dialog_window);
    cx.update(open_update_dialog_window);
    cx.run_until_parked();
    assert!(cx.update(|cx| settings.read(cx).unwrap().recording_target.is_none()));
    cx.update(open_settings_window);
    cx.run_until_parked();
    cx.update(|cx| {
        let view = settings.read(cx).unwrap();
        assert_eq!(view.active_section, SettingsSection::Shortcuts);
        assert_eq!(view.panel_shortcut_draft, "Control+Shift+K");
    });
    let target = cx
        .update(|cx| open_settings_window_at(cx, None, None, SettingsSection::Ocr))
        .unwrap();
    assert_eq!(settings.window_id(), target.window_id());
    assert_eq!(
        cx.update(|cx| settings.read(cx).unwrap().active_section),
        SettingsSection::Ocr
    );
    cx.update(|cx| open_lan_sync_window(cx, None));
    cx.update(|cx| open_lan_sync_window(cx, None));
    let windows = cx.windows();
    assert_eq!(
        windows
            .iter()
            .filter(|h| h.downcast::<SettingsWindow>().is_some())
            .count(),
        1
    );
    assert_eq!(
        windows
            .iter()
            .filter(|h| h.downcast::<LanSyncWindow>().is_some())
            .count(),
        1
    );
    assert_eq!(
        windows
            .iter()
            .filter(|h| h.downcast::<UpdateDialogWindow>().is_some())
            .count(),
        1
    );
}

#[gpui::test]
fn reopening_respects_last_category_by_id_and_the_history_preference(cx: &mut TestAppContext) {
    cx.update(ipaste_gpui::bind_keys);
    let dir = tempfile::tempdir().unwrap();
    let app = start_preview_context(dir.path().to_owned()).unwrap();
    let commands = app.commands();
    commands.seed_demo_if_empty().recv().unwrap();
    let behavior = |value| {
        commands
            .update_settings(SettingsPatch {
                panel_open_behavior: Some(value),
                ..Default::default()
            })
            .recv()
            .unwrap()
    };
    behavior(PanelOpenBehavior::LastSelected);
    let open = |w: &mut gpui::Window, cx: &mut gpui::Context<MainPanelWindow>| {
        MainPanelWindow::new(Some(commands.clone()), w, cx)
    };
    let (panel, vcx) = cx.add_window_view(open);
    wait_for_condition(vcx, |v| v.read(|cx| !panel.read(cx).state.loading));
    vcx.simulate_keystrokes("ctrl-2");
    wait_for_condition(vcx, |v| {
        v.read(|cx| !panel.read(cx).state.category_items.is_empty())
    });
    let original = vcx.read(|cx| panel.read(cx).state.category_order.clone());
    let first = original[0].clone();
    vcx.update(|w, _| w.remove_window());
    vcx.run_until_parked();
    commands
        .change_category(CategoryChange::Reorder {
            order: original.iter().rev().cloned().collect(),
            original,
        })
        .recv()
        .unwrap();

    let (panel, vcx) = cx.add_window_view(open);
    wait_for_condition(vcx, |v| v.read(|cx| !panel.read(cx).state.loading));
    vcx.read(|cx| {
        let state = &panel.read(cx).state;
        assert_eq!(
            state.collection,
            PanelCollection::Category { id: first.clone() }
        );
        assert_eq!(state.selected_id, Some(state.category_items[0].id.clone()));
        assert!(state.search_text.is_empty());
    });
    vcx.update(|w, _| w.remove_window());
    vcx.run_until_parked();
    // 快照可以在构造时同步完成。先等分类恢复，再检查搜索保持当前分类。
    // 先输入再返回快照的顺序由 startup_tests 中的通道精确控制。
    let (typing, vcx) = cx.add_window_view(open);
    wait_for_condition(vcx, |v| v.read(|cx| !typing.read(cx).state.loading));
    vcx.simulate_input("中文");
    wait_for_condition(vcx, |v| {
        v.read(|cx| {
            let state = &typing.read(cx).state;
            !state.loading && state.search_text == "中文"
        })
    });
    vcx.read(|cx| {
        let state = &typing.read(cx).state;
        assert_eq!(state.collection, PanelCollection::Category { id: first });
        assert_eq!(state.search_text, "中文");
        assert!(state.error.is_none());
    });
    vcx.update(|w, _| w.remove_window());
    vcx.run_until_parked();
    behavior(PanelOpenBehavior::History);
    let (panel, vcx) = cx.add_window_view(open);
    wait_for_condition(vcx, |v| v.read(|cx| !panel.read(cx).state.loading));
    assert_eq!(
        vcx.read(|cx| panel.read(cx).state.collection.clone()),
        PanelCollection::History
    );
}
#[gpui::test]
fn sustained_capture_keeps_a_bounded_history_and_never_retargets_delete(cx: &mut TestAppContext) {
    use ipaste_core::events::AppEvent;
    use ipaste_core::model::{ClipItem, ClipPage};
    use ipaste_gpui::keyboard::PanelCommand;
    use ipaste_gpui::main_panel_state::{PanelEffect, PanelEvent};

    const TEXT_BYTES: usize = 16 * 1024;
    let make_clip = |i: usize| ClipItem {
        id: i.to_string(),
        clip_type: "text".into(),
        content_hash: format!("hash-{i}"),
        display_name: None,
        preview_text: format!("Synthetic {i}"),
        text: "a".repeat(TEXT_BYTES),
        source_app: None,
        last_captured_at: "2026-12-20T00:00:00Z".into(),
        favorite_count: 0,
        is_pinned: false,
    };
    let (panel, win) = cx.add_window_view(|w, cx| MainPanelWindow::new(None, w, cx));
    win.update(|window, cx| {
        panel.update(cx, |p, cx| {
            for i in 1..=1000 {
                p.process_events(
                    vec![AppEvent::ClipboardCaptured {
                        clip: make_clip(i),
                        total_count: i,
                    }],
                    false,
                    None,
                    window,
                    cx,
                );
                if i == 80 {
                    assert_eq!(p.state.selected_id.as_deref(), Some("1"));
                }
            }
            assert_eq!(p.state.page.clips.len(), 80);
            assert_eq!(
                p.state
                    .page
                    .clips
                    .iter()
                    .map(|c| c.text.len())
                    .sum::<usize>(),
                80 * TEXT_BYTES
            );
            assert_eq!(p.state.page.total_count, 1000);
            assert_eq!(p.state.row_id(0), Some("1000"));
            assert_eq!(p.state.row_id(79), Some("921"));
            assert!(p.state.page.has_more);
            assert!(p.state.selected_id.is_none());
            for cmd in [PanelCommand::Delete, PanelCommand::Activate] {
                assert!(p.dispatch(PanelEvent::Command(cmd), cx).is_empty());
            }

            let effects = p.dispatch(PanelEvent::LoadMoreHistory, cx);
            let PanelEffect::QueryHistory {
                request_id, offset, ..
            } = &effects[0]
            else {
                panic!("expected history query");
            };
            assert_eq!(*offset, 80);
            p.dispatch(
                PanelEvent::HistoryPageLoaded {
                    request_id: *request_id,
                    page: ClipPage {
                        clips: (841..=920).rev().map(make_clip).collect(),
                        has_more: true,
                        all_count: 1000,
                        total_count: 1000,
                        text_count: 1000,
                        image_count: 0,
                    },
                    append: true,
                },
                cx,
            );
            p.dispatch(PanelEvent::SelectItem("900".into()), cx);
            p.process_events(
                vec![AppEvent::ClipboardCaptured {
                    clip: make_clip(1001),
                    total_count: 1001,
                }],
                false,
                None,
                window,
                cx,
            );
            assert_eq!(p.state.page.clips.len(), 160);
            assert_eq!(p.state.row_id(159), Some("842"));
            assert_eq!(p.state.selected_id.as_deref(), Some("900"));
        });
    });
}

fn repeat_key(win: &mut VisualTestContext, key: &str) {
    win.simulate_event(gpui::KeyDownEvent {
        keystroke: gpui::Keystroke::parse(key).unwrap(),
        is_held: true,
    });
}

#[gpui::test]
fn held_panel_shortcuts_do_not_resume_capture_or_toggle_layout_twice(cx: &mut TestAppContext) {
    cx.update(ipaste_gpui::bind_keys);
    let dir = tempfile::tempdir().unwrap();
    let app = start_preview_context(dir.path().to_owned()).unwrap();
    let sync = app.sync();
    let (panel, win) =
        cx.add_window_view(|w, cx| MainPanelWindow::new(Some(app.commands()), w, cx));
    wait_for_condition(win, |v| v.read(|a| !panel.read(a).state.loading));
    win.simulate_keystrokes("ctrl-shift-p");
    assert!(sync.capture_paused());
    repeat_key(win, "ctrl-shift-p");
    assert!(sync.capture_paused(), "按住暂停键不能重新开启捕获");
    win.simulate_keystrokes("ctrl-shift-p");
    assert!(!sync.capture_paused());

    let initial = win.read(|a| panel.read(a).layout);
    win.simulate_keystrokes("ctrl-l");
    let changed = win.read(|a| panel.read(a).layout);
    assert_ne!(initial, changed);
    repeat_key(win, "ctrl-l");
    assert_eq!(win.read(|a| panel.read(a).layout), changed);
    app.shutdown();
}

#[gpui::test]
fn held_keys_navigate_the_list_without_deleting_or_opening_rows(cx: &mut TestAppContext) {
    use gpui::{point, px, size, Focusable, Modifiers};
    cx.update(ipaste_gpui::bind_keys);
    let dir = tempfile::tempdir().unwrap();
    let app = start_preview_context(dir.path().to_owned()).unwrap();
    let commands = app.commands();
    commands.seed_demo_if_empty().recv().unwrap();
    let (panel, win) =
        cx.add_window_view(|w, cx| MainPanelWindow::new(Some(commands.clone()), w, cx));
    wait_for_condition(win, |v| v.read(|a| !panel.read(a).state.loading));
    win.simulate_resize(size(px(420.), px(480.)));
    super::redraw(win);
    let list = win.debug_bounds("panel-list").unwrap();
    win.simulate_click(
        point(list.center().x, list.origin.y + px(20.)),
        Modifiers::default(),
    );
    win.update(|w, cx| {
        let search = panel.read(cx).search_input.read(cx);
        assert!(!search.focus_handle(cx).is_focused(w));
    });
    let selected = |win: &VisualTestContext| win.read(|a| panel.read(a).state.selected_index());
    assert_eq!(selected(win), Some(0));
    repeat_key(win, "down");
    assert_eq!(selected(win), Some(1));
    let before = commands.snapshot().recv().unwrap().page.total_count;
    let windows = win.read(|a| a.windows().len());
    for key in ["delete", "backspace", "space", "enter", "escape"] {
        repeat_key(win, key);
    }
    assert_eq!(win.read(|a| a.windows().len()), windows);
    assert_eq!(selected(win), Some(1));
    assert_eq!(commands.snapshot().recv().unwrap().page.total_count, before);
    app.shutdown();
}

#[gpui::test]
fn held_backspace_clears_search_without_deleting_a_clip(cx: &mut TestAppContext) {
    cx.update(ipaste_gpui::bind_keys);
    let dir = tempfile::tempdir().unwrap();
    let app = start_preview_context(dir.path().to_owned()).unwrap();
    let commands = app.commands();
    commands.seed_demo_if_empty().recv().unwrap();
    let (panel, win) =
        cx.add_window_view(|w, cx| MainPanelWindow::new(Some(commands.clone()), w, cx));
    wait_for_condition(win, |v| v.read(|a| !panel.read(a).state.loading));
    let before = commands.snapshot().recv().unwrap().page;
    win.simulate_input("中文");
    win.simulate_keystrokes("backspace");
    repeat_key(win, "backspace");
    wait_for_condition(win, |v| {
        v.read(|a| {
            let state = &panel.read(a).state;
            state.search_text.is_empty() && !state.loading && state.row_count() == 8
        })
    });
    repeat_key(win, "backspace");
    repeat_key(win, "delete");
    assert_eq!(
        commands.snapshot().recv().unwrap().page.total_count,
        before.total_count
    );
    // 松开后重新按键，保留项目已有的空搜索框删除行为。
    win.simulate_keystrokes("delete");
    assert_eq!(
        commands.snapshot().recv().unwrap().page.total_count,
        before.total_count - 1
    );
    app.shutdown();
}

#[gpui::test]
fn held_enter_cannot_activate_after_an_ime_cancel_or_repeat_a_paste(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    cx.update(ipaste_gpui::bind_keys);
    let dir = tempfile::tempdir().unwrap();
    let app = start_preview_context(dir.path().to_owned()).unwrap();
    let commands = app.commands();
    commands.seed_demo_if_empty().recv().unwrap();
    let (panel, win) =
        cx.add_window_view(|w, cx| MainPanelWindow::new(Some(commands.clone()), w, cx));
    wait_for_condition(win, |v| v.read(|a| !panel.read(a).state.loading));
    let events = app.subscribe();
    let input = win.read(|cx| panel.read(cx).search_input.clone());
    win.update(|window, cx| {
        input.update(cx, |input, cx| {
            input.replace_and_mark_text_in_range(None, "组词", None, window, cx);
        })
    });
    win.simulate_keystrokes("escape");
    assert!(!win.read(|a| input.read(a).is_composing()));
    let pasted = || {
        commands.settings().recv().unwrap();
        events
            .drain()
            .iter()
            .filter(|e| matches!(e, ipaste_core::events::AppEvent::PasteCompleted { .. }))
            .count()
    };
    repeat_key(win, "enter");
    assert_eq!(pasted(), 0);
    win.simulate_keystrokes("enter");
    repeat_key(win, "enter");
    assert_eq!(pasted(), 1);
    app.shutdown();
}

#[gpui::test]
fn reactivation_discards_only_uncommitted_preedit(cx: &mut TestAppContext) {
    use gpui::{EntityInputHandler, Focusable};
    cx.update(ipaste_gpui::bind_keys);
    let dir = tempfile::tempdir().unwrap();
    let app = start_preview_context(dir.path().to_owned()).unwrap();
    let commands = app.commands();
    let toggle = |cx: &mut TestAppContext, current| {
        cx.update(|cx| toggle_main_panel(cx, current, &commands, None, &LaunchOptions::default()))
    };
    let first = toggle(cx, None).unwrap();
    let mut win = VisualTestContext::from_window(first.into(), cx);
    win.update(|w, _| w.activate_window());
    win.run_until_parked();
    assert_eq!(cx.update(|cx| first.is_active(cx)), Some(true));
    win.simulate_input("已确认");
    let input = win.read(|a| first.read(a).unwrap().search_input.clone());
    win.update(|w, cx| {
        input.update(cx, |i, cx| {
            i.replace_and_mark_text_in_range(None, "pinyin", None, w, cx);
        })
    });
    let second = cx
        .update(|app| open_settings_window_at(app, None, None, SettingsSection::General))
        .unwrap();
    second.update(cx, |_, w, _| w.activate_window()).unwrap();
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| first.is_active(cx)), Some(false));
    win.update(|w, cx| {
        input.update(cx, |i, cx| {
            i.replace_and_mark_text_in_range(None, "pin", None, w, cx);
            i.replace_text_in_range(None, "拼", w, cx);
            assert_eq!(i.text(), "已确认", "inactive panel accepted late IME input");
        });
    });
    toggle(cx, Some(first)).unwrap();
    cx.run_until_parked();
    win.update(|w, cx| {
        assert!(input.read(cx).focus_handle(cx).is_focused(w));
        assert_eq!(input.read(cx).text(), "已确认");
        assert!(!input.read(cx).is_composing());
    });
    win.simulate_input("继续");
    assert_eq!(
        win.read(|a| first.read(a).unwrap().state.search_text.clone()),
        "已确认继续"
    );
    app.shutdown();
}

#[gpui::test]
fn rapid_queries_across_history_and_categories_only_show_the_final_match(cx: &mut TestAppContext) {
    use ipaste_gpui::keyboard::PanelCommand;
    use ipaste_gpui::main_panel_state::PanelEvent;
    use ipaste_gpui::search::TypeFilter;

    let dir = tempfile::tempdir().unwrap();
    let app = start_preview_context(dir.path().to_owned()).unwrap();
    let commands = app.commands();
    commands.seed_demo_if_empty().recv().unwrap();
    let (panel, win) =
        cx.add_window_view(|w, cx| MainPanelWindow::new(Some(commands.clone()), w, cx));
    wait_for_condition(win, |v| v.read(|cx| !panel.read(cx).state.loading));
    win.update(|w, cx| {
        panel.update(cx, |panel, cx| {
            assert!(!panel.state.category_order.is_empty());
            // Queue all effects before allowing the UI to process a single response.
            for n in 0..20 {
                for event in [
                    PanelEvent::SearchTextChanged(format!("missing-{n}")),
                    PanelEvent::SetTypeFilter(TypeFilter::Image),
                    PanelEvent::Command(PanelCommand::SelectCategoryIndex { index: 1 }),
                    PanelEvent::SearchTextChanged(String::new()),
                    PanelEvent::Command(PanelCommand::SelectCategoryIndex { index: 0 }),
                    PanelEvent::SetTypeFilter(TypeFilter::Text),
                ] {
                    panel.dispatch_and_run(event, w, cx);
                }
            }
            panel.dispatch_and_run(PanelEvent::SearchTextChanged("中文检索".into()), w, cx);
        });
    });
    commands.settings().recv().unwrap();
    wait_for_condition(win, |v| v.read(|cx| !panel.read(cx).state.loading));
    win.run_until_parked();
    win.read(|cx| {
        let state = &panel.read(cx).state;
        assert_eq!(state.search_request_id, commands.current_query_request_id());
        assert_eq!(state.collection, PanelCollection::History);
        assert_eq!(state.type_filter, TypeFilter::Text);
        assert_eq!(state.search_text, "中文检索");
        assert_eq!(state.row_count(), 1);
        assert_eq!(state.selected_index(), Some(0));
        assert!(state.page.clips[0].text.contains("中文检索"));
        assert!(state.error.is_none() && !state.loading_more);
    });
    app.shutdown();
}

#[gpui::test]
fn one_input_update_only_queries_the_final_text_and_ignores_old_actions(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    use ipaste_gpui::text_input::TextInputEvent;

    let dir = tempfile::tempdir().unwrap();
    let app = start_preview_context(dir.path().to_owned()).unwrap();
    let commands = app.commands();
    commands.seed_demo_if_empty().recv().unwrap();
    let (panel, win) =
        cx.add_window_view(|w, cx| MainPanelWindow::new(Some(commands.clone()), w, cx));
    wait_for_condition(win, |v| v.read(|cx| !panel.read(cx).state.loading));
    let before = commands.current_query_request_id();
    let events = app.subscribe();
    let input = win.read(|cx| panel.read(cx).search_input.clone());
    win.update(|w, cx| {
        input.update(cx, |field, cx| {
            cx.emit(TextInputEvent::BackspaceOnEmpty);
            field.replace_text_in_range(None, "中", w, cx);
            cx.emit(TextInputEvent::Submitted("中".into()));
            for text in ["文", "检", "索"] {
                field.replace_text_in_range(None, text, w, cx);
            }
        });
    });
    wait_for_condition(win, |v| v.read(|cx| !panel.read(cx).state.loading));
    win.read(|cx| {
        let state = &panel.read(cx).state;
        assert_eq!(state.search_text, "中文检索");
        assert_eq!(state.row_count(), 1);
        assert!(state.page.clips[0].text.contains("中文检索"));
        assert!(state.error.is_none());
    });
    assert_eq!(commands.current_query_request_id(), before + 1);
    assert_eq!(commands.snapshot().recv().unwrap().page.total_count, 8);
    assert!(!events
        .drain()
        .iter()
        .any(|e| matches!(e, ipaste_core::events::AppEvent::PasteCompleted { .. })));
    app.shutdown();
}

#[gpui::test]
fn inactive_panel_does_not_apply_late_enter_delete_or_shortcuts(cx: &mut TestAppContext) {
    cx.update(ipaste_gpui::bind_keys);
    let dir = tempfile::tempdir().unwrap();
    let app = start_preview_context(dir.path().to_owned()).unwrap();
    let commands = app.commands();
    commands.seed_demo_if_empty().recv().unwrap();
    let (panel, win) =
        cx.add_window_view(|w, cx| MainPanelWindow::new(Some(commands.clone()), w, cx));
    win.update(|w, _| w.activate_window());
    wait_for_condition(win, |v| v.read(|a| !panel.read(a).state.loading));
    let initial = win.read(|a| panel.read(a).layout);
    let events = app.subscribe();
    let other = win
        .cx
        .update(|app| open_settings_window_at(app, None, None, SettingsSection::General))
        .unwrap();
    other
        .update(&mut win.cx, |_, w, _| w.activate_window())
        .unwrap();
    win.run_until_parked();
    assert!(!win.update(|w, _| w.is_window_active()));
    win.simulate_keystrokes("enter backspace ctrl-l");
    assert_eq!(commands.snapshot().recv().unwrap().page.total_count, 8);
    assert_eq!(win.read(|a| panel.read(a).layout), initial);
    assert!(!events
        .drain()
        .iter()
        .any(|event| matches!(event, ipaste_core::events::AppEvent::PasteCompleted { .. })));
    app.shutdown();
}

#[gpui::test]
fn shortcut_recorder_ignores_a_key_held_before_recording(cx: &mut TestAppContext) {
    let settings = cx
        .update(|app| open_settings_window_at(app, None, None, SettingsSection::Shortcuts))
        .unwrap();
    let mut win = VisualTestContext::from_window(settings.into(), cx);
    settings
        .update(cx, |s, w, cx| {
            s.handle_shortcuts_action(
                ShortcutsAction::StartRecording(ShortcutTarget::Panel),
                w,
                cx,
            )
        })
        .unwrap();
    repeat_key(&mut win, "ctrl-k");
    assert_eq!(
        cx.update(|a| settings.read(a).unwrap().recording_target),
        Some(ShortcutTarget::Panel)
    );
    repeat_key(&mut win, "escape");
    assert_eq!(
        cx.update(|a| settings.read(a).unwrap().recording_target),
        Some(ShortcutTarget::Panel)
    );
    win.simulate_keystrokes("ctrl-k");
    assert!(cx.update(|a| settings.read(a).unwrap().recording_target.is_none()));
}

#[gpui::test]
fn late_blur_can_only_revoke_its_own_paste_session(cx: &mut TestAppContext) {
    use ipaste_core::model::PasteRequest;

    let dir = tempfile::tempdir().unwrap();
    let app = start_preview_context(dir.path().to_owned()).unwrap();
    let commands = app.commands();
    let first_session = commands.for_panel();
    let (panel, win) =
        cx.add_window_view(|w, cx| MainPanelWindow::new(Some(first_session.clone()), w, cx));
    win.update(|w, _| w.activate_window());
    win.run_until_parked();
    let other = win
        .cx
        .update(|app| open_settings_window_at(app, None, None, SettingsSection::General))
        .unwrap();
    let focus_other = |win: &mut VisualTestContext| {
        other
            .update(&mut win.cx, |_, w, _| w.activate_window())
            .unwrap();
        win.run_until_parked();
        assert!(!win.update(|w, _| w.is_window_active()));
    };
    let paste = |cmds: &ipaste_gpui::AppCommands| {
        let result = cmds
            .apply_clip(
                1,
                PasteRequest {
                    history_id: "fixture".into(),
                    clip_type: "text".into(),
                    text: "synthetic".into(),
                },
            )
            .recv()
            .unwrap();
        assert!(!result.pasted_to_target);
        result.copied_to_clipboard
    };

    focus_other(win);
    assert!(!paste(&first_session), "blur must revoke previous clones");
    win.update(|w, _| w.activate_window());
    win.run_until_parked();
    let clicked = win.read(|a| panel.read(a).commands().unwrap().clone());
    assert!(paste(&clicked), "clicking back still allows a copy");
    let newer = commands.for_panel();
    focus_other(win);
    assert!(!paste(&clicked));
    assert!(paste(&newer), "a late blur revoked the newer panel");
    app.shutdown();
}
