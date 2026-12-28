use super::{redraw, wait_for_condition, MainPanelWindow};
use gpui::{point, px, size, Modifiers, TestAppContext, VisualTestContext};
use ipaste_core::model::{CollectionKind, Language};
use ipaste_core::store::categories::CategoryChange;
use ipaste_gpui::app::start_preview_context;
use ipaste_gpui::main_panel_state::PanelCollection;

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    redraw(cx);
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("missing {selector}"));
    let center = point(
        bounds.origin.x + bounds.size.width / 2.,
        bounds.origin.y + bounds.size.height / 2.,
    );
    cx.simulate_click(center, Modifiers::default());
    cx.run_until_parked();
}

#[gpui::test]
fn category_save_new_and_remove_only_the_snapshot(cx: &mut TestAppContext) {
    cx.update(ipaste_gpui::bind_keys);
    let dir = tempfile::tempdir().unwrap();
    let app = start_preview_context(dir.path().to_owned()).unwrap();
    let commands = app.commands();
    commands.seed_demo_if_empty().recv().unwrap();
    let (view, vcx) =
        cx.add_window_view(|w, cx| MainPanelWindow::new(Some(commands.clone()), w, cx));
    wait_for_condition(vcx, |v| v.read(|a| !view.read(a).state.loading));
    let source = vcx.read(|a| view.read(a).state.page.clips[0].clone());
    let before = commands.snapshot().recv().unwrap();
    vcx.simulate_resize(size(px(420.), px(480.)));
    click(vcx, "category-save");
    click(vcx, "category-new");
    vcx.simulate_keystrokes("backspace delete enter");
    wait_for_condition(vcx, |v| v.debug_bounds("category-error").is_some());
    assert_eq!(commands.snapshot().recv().unwrap().page, before.page);
    assert_eq!(
        commands.list_categories().recv().unwrap(),
        before.categories
    );
    vcx.simulate_input("  资料  ");
    click(vcx, "category-color-4");
    vcx.simulate_keystrokes("enter");
    wait_for_condition(vcx, |v| {
        v.read(|a| view.read(a).state.categories.len() == 3)
    });
    let category = commands.list_categories().recv().unwrap().pop().unwrap();
    assert_eq!(category.name, "资料");
    assert_eq!(category.color, "#DB2777");
    let saved = commands
        .list_category_items(category.id.clone())
        .recv()
        .unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].clip_snapshot_id, source.id);
    assert_eq!(saved[0].text, source.text);
    vcx.simulate_keystrokes("ctrl-4");
    wait_for_condition(vcx, |v| {
        v.read(|a| view.read(a).state.category_items == saved)
    });
    click(vcx, "category-remove");
    wait_for_condition(vcx, |v| {
        v.read(|a| view.read(a).state.category_items.is_empty())
    });
    assert!(commands
        .list_category_items(category.id)
        .recv()
        .unwrap()
        .is_empty());
    assert_eq!(commands.snapshot().recv().unwrap().page, before.page);
}

#[gpui::test]
fn category_edit_reorder_and_reopen_keep_id_and_color(cx: &mut TestAppContext) {
    cx.update(ipaste_gpui::bind_keys);
    let dir = tempfile::tempdir().unwrap();
    let app = start_preview_context(dir.path().to_owned()).unwrap();
    let commands = app.commands();
    commands.seed_demo_if_empty().recv().unwrap();
    let original = commands.list_categories().recv().unwrap();
    let id = original[0].id.clone();
    let (view, vcx) =
        cx.add_window_view(|w, cx| MainPanelWindow::new(Some(commands.clone()), w, cx));
    wait_for_condition(vcx, |v| v.read(|a| !view.read(a).state.loading));
    vcx.simulate_keystrokes("ctrl-2");
    wait_for_condition(vcx, |v| {
        v.read(|a| !view.read(a).state.category_items.is_empty())
    });
    click(vcx, "category-manage");
    click(vcx, "category-edit-0");
    vcx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    });
    vcx.simulate_input("剪贴资料");
    vcx.simulate_keystrokes("tab enter");
    wait_for_condition(vcx, |v| {
        v.read(|a| view.read(a).state.categories[0].name == "剪贴资料")
    });
    vcx.simulate_keystrokes("ctrl-down");
    wait_for_condition(vcx, |v| {
        v.read(|a| view.read(a).state.categories[1].id == id)
    });
    vcx.simulate_keystrokes("escape");
    let edited = commands.list_categories().recv().unwrap();
    assert_eq!(edited[1].color, "#0284C7");
    assert_eq!(edited[1].name, "剪贴资料");
    assert_eq!(edited[0].id, original[1].id);
    assert_eq!(
        vcx.read(|a| view.read(a).state.collection.clone()),
        PanelCollection::Category { id: id.clone() }
    );
    vcx.update(|w, _| w.remove_window());
    vcx.run_until_parked();
    let (reopened, rcx) =
        cx.add_window_view(|w, cx| MainPanelWindow::new(Some(commands.clone()), w, cx));
    wait_for_condition(rcx, |v| v.read(|a| !reopened.read(a).state.loading));
    assert_eq!(
        rcx.read(|a| reopened.read(a).state.categories.clone()),
        edited
    );
    rcx.simulate_keystrokes("ctrl-3");
    wait_for_condition(rcx, |v| {
        v.read(|a| {
            reopened
                .read(a)
                .state
                .category_items
                .iter()
                .any(|item| item.category_id == id)
        })
    });
}

#[gpui::test]
fn category_saving_rejects_changed_source_even_if_selection_refreshes(cx: &mut TestAppContext) {
    cx.update(ipaste_gpui::bind_keys);
    let dir = tempfile::tempdir().unwrap();
    let app = start_preview_context(dir.path().to_owned()).unwrap();
    let commands = app.commands();
    commands.seed_demo_if_empty().recv().unwrap();
    let before = commands.snapshot().recv().unwrap();
    let first = &before.page.clips[0];
    let cat = &before.categories[0].id;
    let original = commands.list_category_items(cat.clone()).recv().unwrap();
    let (view, vcx) =
        cx.add_window_view(|w, cx| MainPanelWindow::new(Some(commands.clone()), w, cx));
    wait_for_condition(vcx, |v| v.read(|a| !view.read(a).state.loading));
    vcx.simulate_keystrokes("ctrl-s");
    commands
        .update_clip_content(
            first.id.clone(),
            CollectionKind::History,
            "已更新的原文".into(),
        )
        .recv()
        .unwrap();
    vcx.update(|w, cx| {
        view.update(cx, |p, cx| {
            p.process_events(
                vec![ipaste_core::events::AppEvent::ListRefreshRequested { generation: 1 }],
                false,
                None,
                w,
                cx,
            );
        })
    });
    wait_for_condition(vcx, |v| v.read(|a| !view.read(a).state.loading));
    click(vcx, "category-choice-0");
    wait_for_condition(vcx, |v| v.debug_bounds("category-error").is_some());
    assert_eq!(
        commands.list_category_items(cat.clone()).recv().unwrap(),
        original
    );
    vcx.simulate_keystrokes("escape ctrl-s enter");
    wait_for_condition(vcx, |v| {
        v.read(|a| view.read(a).state.toast.as_deref() == Some("已保存到分类"))
    });
    let saved = commands.list_category_items(cat.clone()).recv().unwrap();
    assert_eq!(saved.len(), original.len() + 1);
    assert_eq!(saved[0].text, "已更新的原文");
}

#[gpui::test]
fn pinning_snapshot_and_history_uses_separate_ids_and_keeps_selection(cx: &mut TestAppContext) {
    cx.update(ipaste_gpui::bind_keys);
    let dir = tempfile::tempdir().unwrap();
    let app = start_preview_context(dir.path().to_owned()).unwrap();
    let commands = app.commands();
    commands.seed_demo_if_empty().recv().unwrap();
    let before = commands.snapshot().recv().unwrap();
    let clip = &before.page.clips[1];
    let category = &before.categories[0].id;
    let saved = commands
        .save_clip_to_category(clip.id.clone(), category.clone())
        .recv()
        .unwrap();
    let expected_page = commands.snapshot().recv().unwrap().page;
    let (view, vcx) =
        cx.add_window_view(|w, cx| MainPanelWindow::new(Some(commands.clone()), w, cx));
    wait_for_condition(vcx, |v| v.read(|a| !view.read(a).state.loading));
    vcx.simulate_resize(size(px(420.), px(480.)));
    vcx.simulate_keystrokes("down ctrl-p");
    wait_for_condition(vcx, |v| {
        v.read(|a| {
            let state = &view.read(a).state;
            !state.loading && state.page.clips[0].is_pinned && state.page.clips[0].id == clip.id
        })
    });
    assert_eq!(
        vcx.read(|a| view.read(a).state.selected_id.clone())
            .as_ref(),
        Some(&clip.id)
    );
    vcx.simulate_keystrokes("ctrl-2");
    wait_for_condition(vcx, |v| {
        v.read(|a| !view.read(a).state.category_items.is_empty())
    });
    vcx.update(|_, cx| {
        view.update(cx, |p, cx| {
            p.dispatch(super::PanelEvent::SelectItem(saved.id.clone()), cx);
        })
    });
    click(vcx, "panel-pin");
    wait_for_condition(vcx, |v| {
        v.read(|a| {
            let state = &view.read(a).state;
            !state.loading
                && state.category_items[0].id == saved.id
                && state.category_items[0].is_pinned
        })
    });
    vcx.simulate_keystrokes("ctrl-1");
    wait_for_condition(vcx, |v| v.read(|a| !view.read(a).state.loading));
    click(vcx, "panel-pin");
    wait_for_condition(vcx, |v| {
        v.read(|a| !view.read(a).state.page.clips[0].is_pinned)
    });
    assert_eq!(commands.snapshot().recv().unwrap().page, expected_page);
    assert!(
        commands
            .list_category_items(category.clone())
            .recv()
            .unwrap()[0]
            .is_pinned
    );
}

#[gpui::test]
fn category_rail_scrolls_to_long_active_tab_beyond_eight(cx: &mut TestAppContext) {
    cx.update(ipaste_gpui::bind_keys);
    let dir = tempfile::tempdir().unwrap();
    let app = start_preview_context(dir.path().to_owned()).unwrap();
    let commands = app.commands();
    commands.seed_demo_if_empty().recv().unwrap();
    for i in 0..10 {
        commands
            .change_category(CategoryChange::Create {
                name: format!("分类名称很长很长很长的示例{i}"),
                color: "#0284C7".into(),
                source: None,
            })
            .recv()
            .unwrap();
    }
    let (view, vcx) =
        cx.add_window_view(|w, cx| MainPanelWindow::new(Some(commands.clone()), w, cx));
    wait_for_condition(vcx, |v| v.read(|a| !view.read(a).state.loading));
    for width in [420., 479., 480., 560., 720.] {
        vcx.simulate_resize(size(px(width), px(480.)));
        for language in [Language::ZhCn, Language::En] {
            vcx.update(|_, cx| {
                view.update(cx, |p, cx| {
                    p.language = language;
                    cx.notify();
                })
            });
            redraw(vcx);
            let send = vcx.debug_bounds("panel-send").unwrap();
            let pin = vcx.debug_bounds("panel-pin").unwrap();
            assert!(send.left() >= px(0.) && send.right() <= pin.left());
            assert!(pin.left() >= px(0.) && pin.right() <= px(width));
            let save = vcx.debug_bounds("category-save").unwrap();
            let manage = vcx.debug_bounds("category-manage").unwrap();
            assert!(save.right() <= manage.left() && manage.right() <= px(width));
        }
    }
    vcx.simulate_resize(size(px(420.), px(480.)));
    vcx.simulate_keystrokes("shift-tab");
    wait_for_condition(vcx, |v| v.read(|a| !view.read(a).state.loading));
    redraw(vcx);
    assert!(vcx.read(|a| {
        let state = &view.read(a).state;
        state.collection
            == PanelCollection::Category {
                id: state.categories[11].id.clone(),
            }
    }));
    let active = vcx.debug_bounds("category-active").expect("last tab");
    let manage = vcx.debug_bounds("category-manage").unwrap();
    assert!(
        active.left() > px(0.) && active.right() <= manage.left(),
        "{active:?} {manage:?}"
    );
}
