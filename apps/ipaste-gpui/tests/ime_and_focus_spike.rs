//! Task 0.4 GPUI spike：验证 UTF-16 ↔ UTF-8 偏移转换、IME 组合态（marked text）
//! 与焦点/关闭生命周期契约。
//!
//! 说明：本测试运行在 `TestAppContext` 上，不弹真实窗口、不注入 OS 输入。
//! 它直接驱动 `EntityInputHandler` 的 `replace_and_mark_text_in_range` /
//! `marked_text_range` / `text_for_range` / `selected_text_range` / `unmark_text`，
//! 复现 Windows `WM_IME_COMPOSITION` 与 macOS `NSTextInputClient` 传入的 UTF-16 区间。

use gpui::{
    div, prelude::*, px, ClipboardItem, Context, Entity, EntityInputHandler, Focusable,
    IntoElement, Render, TestAppContext, VisualTestContext, Window,
};
use ipaste_gpui::text_input::{
    bind_keys, Enter, MoveDown, MoveEnd, MoveHome, MoveUp, PasteText, SelectLeft, SelectRight,
};
use ipaste_gpui::TextInputWindow;

#[gpui::test]
fn ime_utf16_cjk_and_surrogate_pair_composition_is_safe(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(TextInputWindow::new);

    // 先输入含代理对（😀: UTF-8 4 字节 / UTF-16 2 单元）与中文（你: UTF-8 3 字节 / UTF-16 1 单元）的前缀
    cx.update(|window, cx| {
        view.update(cx, |input, cx| {
            input.replace_text_in_range(None, "a😀你", window, cx);
        });
    });

    // "a"(1) + "😀"(2) + "你"(1) = UTF-16 长度 4
    let sel = cx.update(|window, cx| {
        view.update(cx, |input, cx| {
            input.selected_text_range(false, window, cx).unwrap()
        })
    });
    assert_eq!(sel.range, 4..4, "光标应位于 UTF-16 偏移 4 处");

    // 模拟 IME 组合：在当前光标处写入带标记的拼音 "zhong"，光标位于拼音第 2 个 UTF-16 单元
    cx.update(|window, cx| {
        view.update(cx, |input, cx| {
            input.replace_and_mark_text_in_range(None, "zhong", Some(2..2), window, cx);
        });
    });

    assert_eq!(current_text(&view, cx), "a😀你zhong");
    let marked =
        cx.update(|window, cx| view.update(cx, |input, cx| input.marked_text_range(window, cx)));
    assert_eq!(
        marked,
        Some(4..9),
        "marked_text_range 应返回 UTF-16 区间 4..9"
    );

    let comp_sel = cx.update(|window, cx| {
        view.update(cx, |input, cx| {
            input.selected_text_range(false, window, cx).unwrap()
        })
    });
    assert_eq!(
        comp_sel.range,
        6..6,
        "组合态内相对选区 Some(2..2) 应映射到全局 UTF-16 偏移 6..6"
    );

    // 通过 UTF-16 区间读取 "😀你"（UTF-16 1..4，对应 UTF-8 字节 1..8）
    let (slice, adjusted) = cx.update(|window, cx| {
        view.update(cx, |input, cx| {
            let mut adjusted = None;
            let text = input.text_for_range(1..4, &mut adjusted, window, cx);
            (text, adjusted)
        })
    });
    assert_eq!(slice.as_deref(), Some("😀你"));
    assert_eq!(adjusted, Some(1..4));

    // IME 上屏：replace_text_in_range(None, "中") 应替换 marked_range 并清除标记态
    cx.update(|window, cx| {
        view.update(cx, |input, cx| {
            input.replace_text_in_range(None, "中", window, cx);
        });
    });

    assert_eq!(current_text(&view, cx), "a😀你中");
    let marked_after =
        cx.update(|window, cx| view.update(cx, |input, cx| input.marked_text_range(window, cx)));
    assert_eq!(marked_after, None, "IME 上屏后应清除 marked_text_range");

    let sel_after = cx.update(|window, cx| {
        view.update(cx, |input, cx| {
            input.selected_text_range(false, window, cx).unwrap()
        })
    });
    // "a"(1) + "😀"(2) + "你"(1) + "中"(1) = 5
    assert_eq!(sel_after.range, 5..5);
}

#[gpui::test]
fn ime_composition_blocks_submit_and_escape_clears_marked_text(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(TextInputWindow::new);

    cx.update(|window, cx| {
        view.update(cx, |input, cx| {
            input.replace_and_mark_text_in_range(None, "nihao", None, window, cx);
        });
    });

    assert!(
        cx.read(|app| view.read(app).is_composing()),
        "IME 组合期间 is_composing() 应为 true（阻断 Enter/Esc 触发面板提交或关闭）"
    );
    assert_eq!(
        cx.read(|app| view.read(app).marked_text().map(str::to_owned)),
        Some("nihao".to_string())
    );

    // 取消组合（模拟 Windows GCS_COMPSTR 空串）
    cx.update(|window, cx| {
        view.update(cx, |input, cx| {
            input.replace_text_in_range(None, "", window, cx);
        });
    });

    assert!(
        !cx.read(|app| view.read(app).is_composing()),
        "清除组合文本后 is_composing() 应恢复为 false"
    );
    assert_eq!(current_text(&view, cx), "");

    // 再次进入组合态并模拟 macOS unmark_text
    cx.update(|window, cx| {
        view.update(cx, |input, cx| {
            input.replace_and_mark_text_in_range(None, "kana", None, window, cx);
        });
    });
    assert!(cx.read(|app| view.read(app).is_composing()));
    cx.update(|window, cx| {
        view.update(cx, |input, cx| {
            input.unmark_text(window, cx);
        });
    });
    assert!(
        !cx.read(|app| view.read(app).is_composing()),
        "unmark_text 后 is_composing() 应恢复为 false"
    );
    assert_eq!(current_text(&view, cx), "kana");
}

#[gpui::test]
fn ime_bounds_for_range_returns_valid_geometry_after_paint(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(TextInputWindow::new);

    cx.update(|window, cx| {
        view.update(cx, |input, cx| {
            input.replace_text_in_range(None, "你好😀", window, cx);
        });
    });
    // 触发一次布局与绘制以填充文本排版结果
    cx.run_until_parked();

    let bounds = cx.update(|window, cx| {
        let viewport = window.bounds();
        view.update(cx, |input, cx| {
            input.bounds_for_range(0..4, viewport, window, cx)
        })
    });
    let bounds = bounds.expect("绘制后 bounds_for_range 应返回可供平台定位 IME 候选窗的矩形");
    assert!(
        f32::from(bounds.size.width) > 0.0,
        "bounds_for_range 宽度应大于 0，实际 {:?}",
        bounds.size
    );
    assert!(
        f32::from(bounds.size.height) > 0.0,
        "bounds_for_range 高度应大于 0，实际 {:?}",
        bounds.size
    );
}

#[gpui::test]
fn window_activation_and_should_close_callbacks_work_cleanly(cx: &mut TestAppContext) {
    let (view, cx) = cx.add_window_view(TextInputWindow::new);

    let active_before = cx.read(|app| view.read(app).is_window_active());
    let window_active = cx.update(|window, _| window.is_window_active());
    assert_eq!(
        active_before, window_active,
        "视图记录的激活态应与窗口当前激活态一致"
    );

    assert!(cx.simulate_close(), "should-close 处理器应允许关闭");
    cx.update(|window, _cx| window.remove_window());
    cx.run_until_parked();
    assert!(cx.windows().is_empty(), "窗口关闭后仍留在应用的窗口列表里");
}

#[gpui::test]
fn multiline_input_wraps_long_prompt_and_supports_enter_and_vertical_navigation(
    cx: &mut TestAppContext,
) {
    struct NarrowMultilineHost {
        input: Entity<TextInputWindow>,
    }

    impl Render for NarrowMultilineHost {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().w(px(240.)).p(px(8.)).child(self.input.clone())
        }
    }

    cx.update(bind_keys);
    let (host, cx) = cx.add_window_view(|window, cx| {
        let input = cx.new(|cx| {
            let mut inp = TextInputWindow::new_embedded(window, cx);
            inp.set_multiline(true);
            inp.set_min_lines(2);
            inp.set_text(
                "Recognize all text in this image. Recognition language: {recognition_language}. Preserve original layout and line breaks strictly.",
                cx,
            );
            inp
        });
        let fh = input.read(cx).focus_handle(cx);
        window.focus(&fh);
        NarrowMultilineHost { input }
    });
    let input = cx.read(|app| host.read(app).input.clone());
    cx.run_until_parked();

    let wrapped_bounds = cx
        .read(|app| input.read(app).last_bounds())
        .expect("多行输入在绘制后应记录布局边界");
    assert!(
        f32::from(wrapped_bounds.size.height) > 44.0,
        "长提示词在 240px 容器内应自动换行增高（> 44px），实际 {:?}",
        wrapped_bounds.size
    );

    // 按 Enter 应插入 `\n`，而非仅发出 Submitted
    cx.dispatch_action(Enter);
    cx.run_until_parked();
    assert!(current_text(&input, cx).ends_with('\n'));

    // 粘贴含 CRLF 的文本应规范化并保留 `\n`
    cx.update(|_window, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string("lineA\r\nlineB".into()));
    });
    cx.dispatch_action(PasteText);
    cx.run_until_parked();
    assert!(current_text(&input, cx).ends_with("lineA\nlineB"));

    // Home / End 停留在当前逻辑行，Up / Down 跨行移动，Shift+方向键形成非空选区
    cx.dispatch_action(MoveHome);
    cx.run_until_parked();
    let sel_home = cx.update(|window, cx| {
        input.update(cx, |inp, cx| {
            inp.selected_text_range(false, window, cx).unwrap()
        })
    });
    assert_eq!(sel_home.range.start, sel_home.range.end);
    let after_home_text = cx.update(|window, cx| {
        let mut actual = None;
        input.update(cx, |inp, cx| {
            inp.text_for_range(
                sel_home.range.start..sel_home.range.start + 5,
                &mut actual,
                window,
                cx,
            )
        })
    });
    assert_eq!(after_home_text.as_deref(), Some("lineB"));

    cx.dispatch_action(MoveUp);
    cx.run_until_parked();
    let sel_up = cx.update(|window, cx| {
        input.update(cx, |inp, cx| {
            inp.selected_text_range(false, window, cx).unwrap()
        })
    });
    assert!(
        sel_up.range.start < sel_home.range.start,
        "Up 应将光标移至上一行"
    );

    cx.dispatch_action(MoveDown);
    cx.dispatch_action(MoveEnd);
    cx.run_until_parked();
    let sel_end = cx.update(|window, cx| {
        input.update(cx, |inp, cx| {
            inp.selected_text_range(false, window, cx).unwrap()
        })
    });
    assert_eq!(
        sel_end.range.end,
        cx.read(|app| input.read(app).utf16_len()),
        "Down + End 应回到最后一行行尾"
    );

    cx.dispatch_action(SelectLeft);
    cx.run_until_parked();
    assert!(cx.read(|app| input.read(app).has_selection()));
    cx.dispatch_action(SelectRight);
    cx.run_until_parked();
    assert!(!cx.read(|app| input.read(app).has_selection()));
}

#[gpui::test]
fn single_line_input_scrolls_horizontally_to_keep_caret_visible(cx: &mut TestAppContext) {
    struct NarrowSingleLineHost {
        input: Entity<TextInputWindow>,
    }

    impl Render for NarrowSingleLineHost {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .w(px(180.))
                .overflow_hidden()
                .child(self.input.clone())
        }
    }

    cx.update(bind_keys);
    let (host, cx) = cx.add_window_view(|window, cx| {
        let input = cx.new(|cx| {
            let mut inp = TextInputWindow::new_embedded(window, cx);
            inp.set_text(
                "https://open.bigmodel.cn/api/coding/paas/v4/chat/completions/very-long-endpoint-path",
                cx,
            );
            inp
        });
        let fh = input.read(cx).focus_handle(cx);
        window.focus(&fh);
        NarrowSingleLineHost { input }
    });
    let input = cx.read(|app| host.read(app).input.clone());
    cx.run_until_parked();

    assert!(
        f32::from(cx.read(|app| input.read(app).horizontal_scroll_offset())) > 0.0,
        "长单行 URL 光标位于末尾时应自动向右水平滚动"
    );

    cx.dispatch_action(MoveHome);
    cx.run_until_parked();
    assert_eq!(
        f32::from(cx.read(|app| input.read(app).horizontal_scroll_offset())),
        0.0,
        "回到行首后水平滚动偏移应复位为 0"
    );
}

fn current_text(view: &Entity<TextInputWindow>, cx: &mut VisualTestContext) -> String {
    cx.read(|app| view.read(app).text().to_owned())
}
