//! 最小文本输入视图：把焦点交给自己的 `FocusHandle`，在 paint 阶段注册输入处理器，
//! 文本由 GPUI 的键盘/IME 链路（`InputHandler::replace_text_in_range`）写入。

use std::ops::Range;

use gpui::{
    Bounds, Context, ElementInputHandler, EntityInputHandler, FocusHandle, IntoElement, Pixels,
    Point, Render, UTF16Selection, Window, canvas, div, prelude::*,
};

/// 单行文本输入框（spike 级实现：只在光标位置插入，不做光标移动与选区编辑）。
pub struct TextInputWindow {
    focus_handle: FocusHandle,
    text: String,
}

impl TextInputWindow {
    /// 建视图时抢焦点，并登记关闭处理器：返回 true 表示同意关闭。
    /// 处理器只投票、不自己移除窗口——真实平台（如 Windows 的 WM_CLOSE）在放行后
    /// 才销毁窗口，测试里的 `simulate_close` 也沿用了同一契约。
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle);
        window.on_window_should_close(cx, |_, _cx| true);

        Self {
            focus_handle,
            text: String::new(),
        }
    }

    /// 输入框当前文本。
    pub fn text(&self) -> &str {
        &self.text
    }
}

impl Render for TextInputWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focus_handle = self.focus_handle.clone();
        let entity = cx.entity();

        div()
            .size_full()
            .track_focus(&self.focus_handle)
            .child(self.text.clone())
            // 输入处理器只能在 paint 阶段注册，canvas 是最省事的 paint 钩子。
            .child(canvas(
                |_bounds, _window, _cx| (),
                move |bounds, _state, window, cx| {
                    window.handle_input(
                        &focus_handle,
                        ElementInputHandler::new(bounds, entity),
                        cx,
                    );
                },
            ))
    }
}

impl EntityInputHandler for TextInputWindow {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        _adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        self.text.get(range).map(str::to_owned)
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let cursor = self.text.encode_utf16().count();
        Some(UTF16Selection {
            range: cursor..cursor,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        None
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {}

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match range {
            Some(range) => self.text.replace_range(range, text),
            None => self.text.push_str(text),
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace_text_in_range(range, new_text, window, cx);
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(element_bounds)
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}
