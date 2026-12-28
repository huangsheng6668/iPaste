//! 文本输入视图（支持单行水平滚动与多行自动换行编辑）：
//! - 使用显式 UTF-16 ↔ UTF-8 索引转换，避免中文与 emoji 代理对导致 panic；
//! - 支持 IME 组合态（`replace_and_mark_text_in_range` / `marked_text_range` / `unmark_text`）；
//! - 单行模式提供光标驱动水平滚动（`scroll_x`）与裁剪遮罩，避免长文本在右侧被裁切无法编辑；
//! - 多行模式通过 GPUI `shape_text` + `request_measured_layout` 实现自动换行、按内容动态增高、
//!   `Enter` 换行、`Up`/`Down` 跨视觉行移动、鼠标拖拽/双击/三击及 `Shift+方向键` 选区；
//! - `Up`/`Down` 仅绑定在 `SpikeMultilineInput` 键上下文，确保主面板单行搜索框仍将上下键交由列表导航。

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    actions, canvas, div, fill, point, prelude::*, px, relative, rgb, rgba, size, App,
    AvailableSpace, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, Element, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable,
    FontWeight, GlobalElementId, Hsla, IntoElement, KeyBinding, KeyDownEvent, LayoutId,
    MouseButton, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, Render, Rgba, ShapedLine,
    SharedString, Size, Style, Subscription, TextAlign, TextRun, TextStyle, UTF16Selection,
    UnderlineStyle, Window, WrapBoundary, WrappedLine,
};
use ipaste_core::util::MASKED_SECRET_SENTINEL;
use unicode_segmentation::UnicodeSegmentation;

use crate::theme::ThemeTokens;

actions!(
    spike_input,
    [
        Backspace,
        Delete,
        Escape,
        Enter,
        SelectAll,
        CopyText,
        CutText,
        PasteText,
        MoveLeft,
        MoveRight,
        MoveUp,
        MoveDown,
        MoveHome,
        MoveEnd,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectHome,
        SelectEnd
    ]
);

/// 注册文本输入框所需按键绑定（同时服务主面板搜索框与设置表单单行/多行输入框）。
pub fn bind_keys(cx: &mut App) {
    #[cfg(target_os = "macos")]
    let platform_bindings = [
        KeyBinding::new("cmd-a", SelectAll, Some("SpikeTextInput")),
        KeyBinding::new("cmd-c", CopyText, Some("SpikeTextInput")),
        KeyBinding::new("cmd-x", CutText, Some("SpikeTextInput")),
        KeyBinding::new("cmd-v", PasteText, Some("SpikeTextInput")),
    ];
    #[cfg(not(target_os = "macos"))]
    let platform_bindings = [
        KeyBinding::new("ctrl-a", SelectAll, Some("SpikeTextInput")),
        KeyBinding::new("ctrl-c", CopyText, Some("SpikeTextInput")),
        KeyBinding::new("ctrl-x", CutText, Some("SpikeTextInput")),
        KeyBinding::new("ctrl-v", PasteText, Some("SpikeTextInput")),
    ];

    cx.bind_keys([
        // 退格、删除、回车和 Esc 需要原始 KeyDownEvent 的 is_held，见 on_edit_key。
        KeyBinding::new("left", MoveLeft, Some("SpikeTextInput")),
        KeyBinding::new("right", MoveRight, Some("SpikeTextInput")),
        KeyBinding::new("home", MoveHome, Some("SpikeTextInput")),
        KeyBinding::new("end", MoveEnd, Some("SpikeTextInput")),
        KeyBinding::new("shift-left", SelectLeft, Some("SpikeTextInput")),
        KeyBinding::new("shift-right", SelectRight, Some("SpikeTextInput")),
        KeyBinding::new("shift-home", SelectHome, Some("SpikeTextInput")),
        KeyBinding::new("shift-end", SelectEnd, Some("SpikeTextInput")),
        // 上下方向键仅在多行文本域内拦截，单行搜索框继续向上冒泡给主面板列表导航
        KeyBinding::new("up", MoveUp, Some("SpikeMultilineInput")),
        KeyBinding::new("down", MoveDown, Some("SpikeMultilineInput")),
        KeyBinding::new("shift-up", SelectUp, Some("SpikeMultilineInput")),
        KeyBinding::new("shift-down", SelectDown, Some("SpikeMultilineInput")),
    ]);
    cx.bind_keys(platform_bindings);
}

/// 将 `s` 中的 UTF-16 代码单元偏移换算为 UTF-8 字节偏移（越界时夹紧至 `s.len()`）。
pub fn utf16_offset_in_str(s: &str, utf16_offset: usize) -> usize {
    let mut utf8_offset = 0;
    let mut utf16_count = 0;
    for ch in s.chars() {
        if utf16_count >= utf16_offset {
            break;
        }
        let next_utf16 = utf16_count + ch.len_utf16();
        if next_utf16 > utf16_offset {
            break;
        }
        utf16_count = next_utf16;
        utf8_offset += ch.len_utf8();
    }
    utf8_offset
}

/// 文本输入视图发出的高层事件（避免在 IME 组合中间态频繁触发搜索查询）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TextInputEvent {
    Changed(String),
    EscapePressed,
    BackspaceOnEmpty,
    Submitted(String),
}

/// 单行/多行文本输入框（UTF-16 安全 + IME 组合态 + 自动换行/水平滚动 + 拖拽选区 + 密文遮罩）。
pub struct TextInputWindow {
    focus_handle: FocusHandle,
    content: SharedString,
    text_revision: u64,
    placeholder: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    // 组词替换选区时保留原文。SharedString 只共享底层文本，不为每次候选变化复制整份草稿。
    before_composition: Option<(SharedString, Range<usize>, bool)>,
    last_layout: Option<ShapedLine>,
    last_wrapped_lines: Vec<WrappedLine>,
    last_line_height: Pixels,
    last_bounds: Option<Bounds<Pixels>>,
    scroll_x: Pixels,
    is_selecting: bool,
    // None before the first activation (including isolated offscreen windows).
    // A deactivated window can still have a logically focused field.
    last_activation: Option<bool>,
    close_window_on_escape: bool,
    embedded: bool,
    multiline: bool,
    min_lines: usize,
    masked: bool,
    clear_sentinel_on_focus: bool,
    theme: ThemeTokens,
    focus_subscriptions: Option<[Subscription; 2]>,
}

impl EventEmitter<TextInputEvent> for TextInputWindow {}

impl TextInputWindow {
    /// 创建视图并抢焦点，监听窗口激活状态，并注册 should-close 处理器。
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut input = Self::new_embedded(window, cx);
        window.focus(&input.focus_handle);
        window.on_window_should_close(cx, |_, _cx| true);
        input.placeholder = "Type or compose IME text (CJK / emoji)...".into();
        input.close_window_on_escape = true;
        input.embedded = false;
        input
    }

    /// 嵌入式输入框不抢窗口焦点，不注册关闭钩子。
    pub fn new_embedded(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut input = Self::new_embedded_detached(cx);
        input.observe_focus(window, cx);
        input
    }

    fn observe_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.last_activation = window.is_window_active().then_some(true);
        self.focus_subscriptions = Some([
            cx.observe_window_activation(window, |input, window, cx| {
                input.last_activation = Some(window.is_window_active());
                if !input.is_window_active() {
                    input.end_edit_session(cx);
                }
                cx.notify();
            }),
            cx.on_blur(&self.focus_handle, window, |input, _, cx| {
                input.end_edit_session(cx);
            }),
        ]);
    }

    fn end_edit_session(&mut self, cx: &mut Context<Self>) {
        self.is_selecting = false;
        // 已由输入法提交的文本没有标记。只撤回仍未确认的组词并恢复原选区。
        if self.is_composing() {
            self.cancel_composition(cx);
        }
    }

    /// 创建无需 `&mut Window` 的嵌入式输入框（适用于异步快照回调内动态重建表单行，如多条 Prompt 编辑器）。
    pub fn new_embedded_detached(cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            content: SharedString::default(),
            text_revision: 0,
            placeholder: SharedString::default(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            before_composition: None,
            last_layout: None,
            last_wrapped_lines: Vec::new(),
            last_line_height: px(20.),
            last_bounds: None,
            scroll_x: px(0.),
            is_selecting: false,
            last_activation: None,
            close_window_on_escape: false,
            embedded: true,
            multiline: false,
            min_lines: 1,
            masked: false,
            clear_sentinel_on_focus: false,
            theme: ThemeTokens::light(),
            focus_subscriptions: None,
        }
    }

    /// 配置非组合态下按 Escape 是否直接关闭宿主窗口（主面板内应设为 `false` 并监听 `EscapePressed`）。
    pub fn set_close_window_on_escape(&mut self, enabled: bool) {
        self.close_window_on_escape = enabled;
    }

    /// 启用嵌入式无边框外观（融入外层 Hairline 搜索胶囊或表单控件，自适应明暗主题）。
    pub fn set_embedded(&mut self, embedded: bool) {
        self.embedded = embedded;
    }

    /// 启用多行自动换行编辑模式（按容器宽度自动折行、`Enter` 插入 `\n`、`Up`/`Down` 跨行移动）。
    pub fn set_multiline(&mut self, multiline: bool) {
        self.multiline = multiline;
        if multiline {
            self.scroll_x = px(0.);
        }
    }

    /// 是否处于多行自动换行编辑模式。
    pub fn is_multiline(&self) -> bool {
        self.multiline
    }

    /// 设置多行编辑器的最小显示行数（不足时保留最小高度，超出时随内容自动增高）。
    pub fn set_min_lines(&mut self, min_lines: usize) {
        self.min_lines = min_lines.max(1);
    }

    /// 启用密文遮罩模式（用于 API Key 等敏感输入：渲染为圆点并禁止复制/剪切）。
    pub fn set_masked(&mut self, masked: bool) {
        self.masked = masked;
    }

    /// 若当前文本等于 `MASKED_SECRET_SENTINEL`，点击聚焦时全选、键入/粘贴时自动覆盖以便填入新密钥。
    pub fn set_clear_sentinel_on_focus(&mut self, enabled: bool) {
        self.clear_sentinel_on_focus = enabled;
    }

    /// 同步当前明暗主题令牌（在宿主渲染前同步，仅主题明暗变化时刷新）。
    pub fn sync_theme(&mut self, theme: ThemeTokens) {
        self.theme = theme;
    }

    /// 更新输入框占位提示文案。
    pub fn set_placeholder(&mut self, placeholder: impl Into<SharedString>) {
        self.placeholder = placeholder.into();
    }

    /// 是否存在非空文本选区（用于放行搜索框内 `Ctrl/Cmd+C`）。
    pub fn has_selection(&self) -> bool {
        !self.selected_range.is_empty()
    }

    /// 单行模式下当前水平滚动偏移（用于测试与可见区诊断）。
    pub fn horizontal_scroll_offset(&self) -> Pixels {
        self.scroll_x
    }

    /// 最近一次绘制时文本元素的实际布局边界（用于测试验证自动换行高度）。
    pub fn last_bounds(&self) -> Option<Bounds<Pixels>> {
        self.last_bounds
    }

    /// 编程式更新文本（不触发 `Changed` 事件，防止 Escape 清空时递归查询）。
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let len = text.len();
        self.text_changed();
        self.content = text.to_string().into();
        self.selected_range = len..len;
        self.selection_reversed = false;
        self.marked_range = None;
        self.before_composition = None;
        self.scroll_x = px(0.);
        self.is_selecting = false;
        cx.notify();
    }

    // Hit testing uses byte indices from the last paint. During an IME
    // replacement those may point into the middle of a new UTF-8 character.
    fn text_changed(&mut self) {
        self.text_revision = self.text_revision.wrapping_add(1);
        self.last_layout = None;
        self.last_wrapped_lines.clear();
    }

    /// 异步保存时用版本判断用户是否继续编辑，无需留存明文副本。
    pub(crate) fn text_revision(&self) -> u64 {
        self.text_revision
    }

    /// 输入框当前文本。
    pub fn text(&self) -> &str {
        &self.content
    }

    /// 是否处于 IME 组合态（用于阻止 Enter/Escape 误提交或误关窗）。
    pub fn is_composing(&self) -> bool {
        self.marked_range.is_some()
    }

    /// 当前 IME 标记文本切片（若存在）。
    pub fn marked_text(&self) -> Option<&str> {
        let range = self.marked_range.as_ref()?;
        self.content.get(range.clone())
    }

    /// 当前窗口是否处于激活态。
    pub fn is_window_active(&self) -> bool {
        self.last_activation == Some(true)
    }

    pub(crate) fn accepts_window_keys(&self, window: &Window) -> bool {
        // An isolated offscreen window can run without a first activation.
        window.is_window_active() || self.last_activation.is_none()
    }

    pub(crate) fn accepts_input(&self, window: &Window) -> bool {
        // GPUI replaces the platform input handler at paint time. Focus can
        // change earlier, while a callback for the previous field is in flight.
        self.focus_handle.is_focused(window) && self.accepts_window_keys(window)
    }

    fn display_byte_offset(&self, offset: usize) -> usize {
        let offset = offset.min(self.content.len());
        if self.masked && !self.multiline {
            self.content[..offset].chars().count() * '•'.len_utf8()
        } else {
            offset
        }
    }

    /// 当前文本的 UTF-16 代码单元长度。
    pub fn utf16_len(&self) -> usize {
        self.content.encode_utf16().count()
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn selection_anchor(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.end
        } else {
            self.selected_range.start
        }
    }

    fn move_to(&mut self, offset: usize) {
        let clamped = offset.min(self.content.len());
        self.selected_range = clamped..clamped;
        self.selection_reversed = false;
    }

    fn select_to(&mut self, offset: usize) {
        let clamped = offset.min(self.content.len());
        let anchor = self.selection_anchor();
        if clamped < anchor {
            self.selected_range = clamped..anchor;
            self.selection_reversed = true;
        } else {
            self.selected_range = anchor..clamped;
            self.selection_reversed = false;
        }
    }

    fn line_start_offset(&self, offset: usize) -> usize {
        let clamped = offset.min(self.content.len());
        if !self.multiline {
            return 0;
        }
        self.content[..clamped]
            .rfind('\n')
            .map(|idx| idx + 1)
            .unwrap_or(0)
    }

    fn line_end_offset(&self, offset: usize) -> usize {
        let clamped = offset.min(self.content.len());
        if !self.multiline {
            return self.content.len();
        }
        self.content[clamped..]
            .find('\n')
            .map(|rel| clamped + rel)
            .unwrap_or(self.content.len())
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        utf16_offset_in_str(&self.content, offset)
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let clamped = offset.min(self.content.len());
        let mut utf16_offset = 0;
        let mut utf8_count = 0;
        for ch in self.content.chars() {
            if utf8_count >= clamped {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }
        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        let start = self.offset_from_utf16(range_utf16.start);
        let end = self.offset_from_utf16(range_utf16.end);
        if start <= end {
            start..end
        } else {
            end..start
        }
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(idx, _)| (idx < offset).then_some(idx))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }

    fn word_range_at(&self, offset: usize) -> Range<usize> {
        let clamped = offset.min(self.content.len());
        if self.content.is_empty() {
            return 0..0;
        }
        for (start, word) in self.content.split_word_bound_indices() {
            let end = start + word.len();
            if clamped >= start && clamped <= end && !word.is_empty() {
                if clamped == end && end < self.content.len() {
                    continue;
                }
                return start..end;
            }
        }
        clamped..clamped
    }

    fn maybe_clear_sentinel(&mut self) -> bool {
        if self.clear_sentinel_on_focus && self.content.as_ref() == MASKED_SECRET_SENTINEL {
            self.text_changed();
            self.content = SharedString::default();
            self.selected_range = 0..0;
            self.selection_reversed = false;
            self.marked_range = None;
            self.scroll_x = px(0.);
            return true;
        }
        false
    }

    fn content_offset_for_display_x(&self, x: Pixels) -> usize {
        let Some(layout) = self.last_layout.as_ref() else {
            return self.content.len();
        };
        let display_idx = layout.closest_index_for_x(x.max(px(0.)));
        if !self.masked {
            return display_idx.min(self.content.len());
        }
        let bullet_len = '•'.len_utf8();
        let char_idx = display_idx / bullet_len;
        self.content
            .char_indices()
            .nth(char_idx)
            .map(|(byte_idx, _)| byte_idx)
            .unwrap_or(self.content.len())
    }

    fn content_offset_for_window_position(&self, position: Point<Pixels>) -> usize {
        let Some(bounds) = self.last_bounds else {
            return self.content.len();
        };
        if self.content.is_empty() {
            return 0;
        }
        if self.multiline {
            if !self.last_wrapped_lines.is_empty() {
                let local = point(position.x - bounds.left(), position.y - bounds.top());
                return index_for_position_in_wrapped_lines(
                    &self.last_wrapped_lines,
                    local,
                    self.last_line_height,
                    self.content.len(),
                );
            }
            return self.content.len();
        }
        let rel_x = (position.x - bounds.left()).max(px(0.)) + self.scroll_x;
        self.content_offset_for_display_x(rel_x)
    }

    fn vertical_target_offset(&self, delta_lines: isize) -> usize {
        let cur = self.cursor_offset();
        if self.content.is_empty() {
            return 0;
        }
        if !self.last_wrapped_lines.is_empty() {
            let line_height = self.last_line_height.max(px(1.));
            if let Some(pos) =
                position_for_index_in_wrapped_lines(&self.last_wrapped_lines, cur, line_height)
            {
                let total_h: Pixels = self
                    .last_wrapped_lines
                    .iter()
                    .map(|l| l.size(line_height).height)
                    .fold(px(0.), |acc, h| acc + h);
                if delta_lines < 0 {
                    if pos.y < line_height * 0.5 {
                        return 0;
                    }
                    let target_y = (pos.y - line_height * 0.5).max(px(0.));
                    return index_for_position_in_wrapped_lines(
                        &self.last_wrapped_lines,
                        point(pos.x, target_y),
                        line_height,
                        self.content.len(),
                    );
                } else {
                    let target_y = pos.y + line_height * 1.5;
                    if target_y >= total_h {
                        return self.content.len();
                    }
                    return index_for_position_in_wrapped_lines(
                        &self.last_wrapped_lines,
                        point(pos.x, target_y),
                        line_height,
                        self.content.len(),
                    );
                }
            }
        }

        // 未完成首次绘制时的逻辑行回退（按 `\n` 换行符定位上一行/下一行同列）
        let cur_line_start = self.line_start_offset(cur);
        let cur_col_chars = self.content[cur_line_start..cur].chars().count();
        if delta_lines < 0 {
            if cur_line_start == 0 {
                return 0;
            }
            let prev_line_end = cur_line_start - 1;
            let prev_line_start = self.line_start_offset(prev_line_end);
            nth_char_byte_offset(&self.content[prev_line_start..prev_line_end], cur_col_chars)
                + prev_line_start
        } else {
            let cur_line_end = self.line_end_offset(cur);
            if cur_line_end >= self.content.len() {
                return self.content.len();
            }
            let next_line_start = cur_line_end + 1;
            let next_line_end = self.line_end_offset(next_line_start);
            nth_char_byte_offset(&self.content[next_line_start..next_line_end], cur_col_chars)
                + next_line_start
        }
    }

    /// 从外层容器点击聚焦输入框；若当前为脱敏哨兵值，仅全选而不清空以免误删原有密钥。
    pub fn focus_from_container(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.clear_sentinel_on_focus && self.content.as_ref() == MASKED_SECRET_SENTINEL {
            self.selected_range = 0..self.content.len();
            self.selection_reversed = false;
        }
        window.focus(&self.focus_handle);
        cx.notify();
    }

    fn on_mouse_down(
        &mut self,
        ev: &gpui::MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.clear_sentinel_on_focus && self.content.as_ref() == MASKED_SECRET_SENTINEL {
            // 仅全选哨兵占位文本：误点后直接保存仍保留原密钥，键入/粘贴则覆盖，Backspace/Delete 则清空。
            self.selected_range = 0..self.content.len();
            self.selection_reversed = false;
            self.is_selecting = false;
        } else if !self.content.is_empty() {
            if ev.click_count >= 3 {
                self.selected_range = 0..self.content.len();
                self.selection_reversed = false;
                self.is_selecting = false;
            } else {
                let offset = self.content_offset_for_window_position(ev.position);
                if ev.click_count == 2 && !self.masked {
                    self.selected_range = self.word_range_at(offset);
                    self.selection_reversed = false;
                    self.is_selecting = false;
                } else if ev.modifiers.shift {
                    self.select_to(offset);
                    self.is_selecting = true;
                } else {
                    self.move_to(offset);
                    self.is_selecting = true;
                }
            }
        }
        window.focus(&self.focus_handle);
        cx.stop_propagation();
        cx.notify();
    }

    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_selecting {
            return;
        }
        if !ev.dragging() {
            self.is_selecting = false;
            return;
        }
        let offset = self.content_offset_for_window_position(ev.position);
        self.select_to(offset);
        cx.notify();
    }

    fn on_mouse_up(&mut self, _ev: &MouseUpEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn replace_text(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        cx: &mut Context<Self>,
    ) {
        self.before_composition = None;
        if self.clear_sentinel_on_focus
            && self.content.as_ref() == MASKED_SECRET_SENTINEL
            && !new_text.is_empty()
        {
            self.text_changed();
            self.content = SharedString::default();
            self.selected_range = 0..0;
            self.marked_range = None;
        }
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());

        let mut next = String::with_capacity(self.content.len() + new_text.len());
        next.push_str(&self.content[..range.start]);
        next.push_str(new_text);
        next.push_str(&self.content[range.end..]);

        let cursor = range.start + new_text.len();
        self.text_changed();
        self.content = next.into();
        self.selected_range = cursor..cursor;
        self.selection_reversed = false;
        self.marked_range = None;
        cx.notify();
        cx.emit(TextInputEvent::Changed(self.content.to_string()));
    }

    fn cancel_composition(&mut self, cx: &mut Context<Self>) {
        if let Some((content, selected, reversed)) = self.before_composition.take() {
            self.text_changed();
            self.content = content;
            self.selected_range = selected;
            self.selection_reversed = reversed;
        }
        self.marked_range = None;
        cx.notify();
    }

    fn edit_action<A: 'static>(
        action: fn(&mut Self, &A, &mut Window, &mut Context<Self>),
    ) -> impl Fn(&mut Self, &A, &mut Window, &mut Context<Self>) + 'static {
        move |field, event, window, cx| {
            if field.accepts_input(window) {
                action(field, event, window, cx);
            } else {
                cx.stop_propagation();
            }
        }
    }

    fn on_edit_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.accepts_input(window) {
            cx.stop_propagation();
            return;
        }
        if event.keystroke.modifiers != gpui::Modifiers::default() {
            return;
        }
        // 按住退格可以连续删字，但删空后须松开再按才能触发宿主的删除动作。
        let held = event.is_held;
        match event.keystroke.key.as_str() {
            "backspace" | "delete" if held && self.content.is_empty() => {}
            "backspace" => self.on_backspace(&Backspace, window, cx),
            "delete" => self.on_delete(&Delete, window, cx),
            "escape" | "esc" if !held => self.on_escape(&Escape, window, cx),
            "enter" | "return" if !held || self.multiline => self.on_enter(&Enter, window, cx),
            "escape" | "esc" | "enter" | "return" => {}
            _ => return,
        }
        cx.stop_propagation();
    }

    fn on_backspace(&mut self, _: &Backspace, _window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        if self.content.is_empty() {
            cx.emit(TextInputEvent::BackspaceOnEmpty);
            return;
        }
        if self.maybe_clear_sentinel() {
            cx.notify();
            cx.emit(TextInputEvent::Changed(String::new()));
            return;
        }
        if self.selected_range.is_empty() {
            let prev = self.previous_boundary(self.cursor_offset());
            self.selected_range = prev..self.cursor_offset();
            self.selection_reversed = false;
        }
        self.replace_text(None, "", cx);
    }

    fn on_delete(&mut self, _: &Delete, _window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        if self.content.is_empty() {
            cx.emit(TextInputEvent::BackspaceOnEmpty);
            return;
        }
        if self.maybe_clear_sentinel() {
            cx.notify();
            cx.emit(TextInputEvent::Changed(String::new()));
            return;
        }
        if self.selected_range.is_empty() {
            let cur = self.cursor_offset();
            if cur >= self.content.len() {
                return;
            }
            let next = self.next_boundary(cur);
            self.selected_range = cur..next;
            self.selection_reversed = false;
        }
        self.replace_text(None, "", cx);
    }

    fn on_escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            self.cancel_composition(cx);
        } else if self.close_window_on_escape {
            window.remove_window();
        } else {
            cx.emit(TextInputEvent::EscapePressed);
        }
    }

    fn on_enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        if self.multiline {
            self.replace_text_in_range(None, "\n", window, cx);
        } else {
            cx.emit(TextInputEvent::Submitted(self.content.to_string()));
        }
    }

    fn on_select_all(&mut self, _: &SelectAll, _window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        self.selected_range = 0..self.content.len();
        self.selection_reversed = false;
        cx.notify();
    }

    fn on_copy_text(&mut self, _: &CopyText, _window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        if self.selected_range.is_empty() {
            // 无文本选区时放行给外层宿主（如主面板 Ctrl/Cmd+C 复制选中剪贴板条目）
            cx.propagate();
            return;
        }
        if self.masked {
            return;
        }
        if let Some(slice) = self.content.get(self.selected_range.clone()) {
            cx.write_to_clipboard(ClipboardItem::new_string(slice.to_string()));
        }
    }

    fn on_cut_text(&mut self, _: &CutText, _window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        if self.selected_range.is_empty() || self.masked {
            return;
        }
        if let Some(slice) = self.content.get(self.selected_range.clone()) {
            cx.write_to_clipboard(ClipboardItem::new_string(slice.to_string()));
        }
        self.replace_text(None, "", cx);
    }

    fn on_paste_text(&mut self, _: &PasteText, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        let Some(raw) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        let sanitized = if self.multiline {
            raw.replace("\r\n", "\n").replace('\r', "\n")
        } else {
            raw.replace(['\r', '\n'], " ")
        };
        if sanitized.is_empty() {
            return;
        }
        let _ = self.maybe_clear_sentinel();
        self.replace_text_in_range(None, &sanitized, window, cx);
    }

    fn on_move_left(&mut self, _: &MoveLeft, _window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        let target = if self.selected_range.is_empty() {
            self.previous_boundary(self.cursor_offset())
        } else {
            self.selected_range.start
        };
        self.move_to(target);
        cx.notify();
    }

    fn on_move_right(&mut self, _: &MoveRight, _window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        let target = if self.selected_range.is_empty() {
            self.next_boundary(self.cursor_offset())
        } else {
            self.selected_range.end
        };
        self.move_to(target);
        cx.notify();
    }

    fn on_move_up(&mut self, _: &MoveUp, _window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() || !self.multiline {
            return;
        }
        let target = self.vertical_target_offset(-1);
        self.move_to(target);
        cx.notify();
    }

    fn on_move_down(&mut self, _: &MoveDown, _window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() || !self.multiline {
            return;
        }
        let target = self.vertical_target_offset(1);
        self.move_to(target);
        cx.notify();
    }

    fn on_move_home(&mut self, _: &MoveHome, _window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        let target = self.line_start_offset(self.cursor_offset());
        self.move_to(target);
        cx.notify();
    }

    fn on_move_end(&mut self, _: &MoveEnd, _window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        let target = self.line_end_offset(self.cursor_offset());
        self.move_to(target);
        cx.notify();
    }

    fn on_select_left(&mut self, _: &SelectLeft, _window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        let target = self.previous_boundary(self.cursor_offset());
        self.select_to(target);
        cx.notify();
    }

    fn on_select_right(&mut self, _: &SelectRight, _window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        let target = self.next_boundary(self.cursor_offset());
        self.select_to(target);
        cx.notify();
    }

    fn on_select_up(&mut self, _: &SelectUp, _window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() || !self.multiline {
            return;
        }
        let target = self.vertical_target_offset(-1);
        self.select_to(target);
        cx.notify();
    }

    fn on_select_down(&mut self, _: &SelectDown, _window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() || !self.multiline {
            return;
        }
        let target = self.vertical_target_offset(1);
        self.select_to(target);
        cx.notify();
    }

    fn on_select_home(&mut self, _: &SelectHome, _window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        let target = self.line_start_offset(self.cursor_offset());
        self.select_to(target);
        cx.notify();
    }

    fn on_select_end(&mut self, _: &SelectEnd, _window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            return;
        }
        let target = self.line_end_offset(self.cursor_offset());
        self.select_to(target);
        cx.notify();
    }
}

impl Focusable for TextInputWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TextInputWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 异步构建的提示词输入框在首次挂到窗口时才有 Window。
        if self.focus_subscriptions.is_none() {
            self.observe_focus(window, cx);
        }
        let entity = cx.entity();
        let key_ctx = if self.multiline {
            "SpikeTextInput SpikeMultilineInput"
        } else {
            "SpikeTextInput"
        };

        let base = div()
            .w_full()
            .min_w_0()
            .key_context(key_ctx)
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_key_down(cx.listener(Self::on_edit_key))
            .on_action(cx.listener(Self::edit_action(Self::on_backspace)))
            .on_action(cx.listener(Self::edit_action(Self::on_delete)))
            .on_action(cx.listener(Self::edit_action(Self::on_escape)))
            .on_action(cx.listener(Self::edit_action(Self::on_enter)))
            .on_action(cx.listener(Self::edit_action(Self::on_select_all)))
            .on_action(cx.listener(Self::edit_action(Self::on_copy_text)))
            .on_action(cx.listener(Self::edit_action(Self::on_cut_text)))
            .on_action(cx.listener(Self::edit_action(Self::on_paste_text)))
            .on_action(cx.listener(Self::edit_action(Self::on_move_left)))
            .on_action(cx.listener(Self::edit_action(Self::on_move_right)))
            .on_action(cx.listener(Self::edit_action(Self::on_move_up)))
            .on_action(cx.listener(Self::edit_action(Self::on_move_down)))
            .on_action(cx.listener(Self::edit_action(Self::on_move_home)))
            .on_action(cx.listener(Self::edit_action(Self::on_move_end)))
            .on_action(cx.listener(Self::edit_action(Self::on_select_left)))
            .on_action(cx.listener(Self::edit_action(Self::on_select_right)))
            .on_action(cx.listener(Self::edit_action(Self::on_select_up)))
            .on_action(cx.listener(Self::edit_action(Self::on_select_down)))
            .on_action(cx.listener(Self::edit_action(Self::on_select_home)))
            .on_action(cx.listener(Self::edit_action(Self::on_select_end)));

        if self.embedded {
            return base
                .text_size(px(13.))
                .line_height(px(20.))
                .font_weight(if self.multiline {
                    FontWeight::NORMAL
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(self.theme.text_1)
                .child(SpikeTextElement { input: entity })
                .child(canvas(|_b, _w, _c| (), |_b, _s, _w, _c| ()));
        }

        base.rounded(px(6.))
            .border_1()
            .border_color(if self.is_window_active() {
                rgb(0x0f766e)
            } else {
                rgb(0x94a3b8)
            })
            .bg(rgb(0xffffff))
            .px(px(10.))
            .py(px(8.))
            .text_size(px(15.))
            .line_height(px(22.))
            .text_color(rgb(0x0f172a))
            .child(SpikeTextElement { input: entity })
            // 保留最小画布挂钩以在无显式布局尺寸时仍稳健完成首帧 paint
            .child(canvas(|_b, _w, _c| (), |_b, _s, _w, _c| ()))
    }
}

impl EntityInputHandler for TextInputWindow {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        self.content.get(range).map(str::to_owned)
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.accepts_input(window) {
            return;
        }
        // Some IMEs commit the current marked string without sending a final replacement.
        if self.marked_range.take().is_some() {
            if self
                .before_composition
                .take()
                .is_some_and(|(old, _, _)| old != self.content)
            {
                cx.emit(TextInputEvent::Changed(self.content.to_string()));
            }
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.accepts_input(window) {
            return;
        }
        // Windows can send a second empty IME cancellation after restoring a
        // selection. Deliberate deletions use replace_text or an explicit range.
        if new_text.is_empty() && range_utf16.is_none() {
            if self.is_composing() {
                self.cancel_composition(cx);
            }
            return;
        }
        self.replace_text(range_utf16, new_text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.accepts_input(window) {
            return;
        }
        if new_text.is_empty() {
            self.cancel_composition(cx);
            return;
        }
        if self.before_composition.is_none() {
            self.before_composition = Some((
                self.content.clone(),
                self.selected_range.clone(),
                self.selection_reversed,
            ));
        }
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());

        let mut next = String::with_capacity(self.content.len() + new_text.len());
        next.push_str(&self.content[..range.start]);
        next.push_str(new_text);
        next.push_str(&self.content[range.end..]);

        self.text_changed();
        self.content = next.into();
        self.marked_range = Some(range.start..range.start + new_text.len());

        // 关键修复：new_selected_range_utf16 相对 new_text（而非旧 self.content）解释，
        // 再整体平移 range.start；避免旧文本长度不同导致越界或偏移错位。
        self.selected_range = new_selected_range_utf16
            .map(|rel| {
                let rel_start = utf16_offset_in_str(new_text, rel.start);
                let rel_end = utf16_offset_in_str(new_text, rel.end);
                let (lo, hi) = if rel_start <= rel_end {
                    (rel_start, rel_end)
                } else {
                    (rel_end, rel_start)
                };
                (range.start + lo)..(range.start + hi)
            })
            .unwrap_or_else(|| {
                let end = range.start + new_text.len();
                end..end
            });
        self.selection_reversed = false;
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range_utf16);
        if self.multiline {
            if self.last_wrapped_lines.is_empty() {
                return None;
            }
            let line_height = self.last_line_height.max(px(1.));
            let start_pos = position_for_index_in_wrapped_lines(
                &self.last_wrapped_lines,
                range.start,
                line_height,
            )?;
            let end_pos = position_for_index_in_wrapped_lines(
                &self.last_wrapped_lines,
                range.end,
                line_height,
            )
            .unwrap_or(start_pos);
            let min_x = start_pos.x.min(end_pos.x);
            let max_x = start_pos.x.max(end_pos.x).max(min_x + px(1.));
            let min_y = start_pos.y.min(end_pos.y);
            let max_y = start_pos.y.max(end_pos.y) + line_height;
            return Some(Bounds::from_corners(
                point(element_bounds.left() + min_x, element_bounds.top() + min_y),
                point(element_bounds.left() + max_x, element_bounds.top() + max_y),
            ));
        }
        let last_layout = self.last_layout.as_ref()?;
        Some(Bounds::from_corners(
            point(
                element_bounds.left()
                    + last_layout.x_for_index(self.display_byte_offset(range.start))
                    - self.scroll_x,
                element_bounds.top(),
            ),
            point(
                element_bounds.left()
                    + last_layout.x_for_index(self.display_byte_offset(range.end))
                    - self.scroll_x,
                element_bounds.bottom(),
            ),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let local = self.last_bounds?.localize(&point)?;
        if self.multiline {
            if self.last_wrapped_lines.is_empty() {
                return None;
            }
            let utf8_index = index_for_position_in_wrapped_lines(
                &self.last_wrapped_lines,
                local,
                self.last_line_height,
                self.content.len(),
            );
            return Some(self.offset_to_utf16(utf8_index));
        }
        let last_layout = self.last_layout.as_ref()?;
        if !self.masked && last_layout.text.as_ref() != self.content.as_ref() {
            return None;
        }
        let utf8_index = self.content_offset_for_display_x(local.x + self.scroll_x);
        Some(self.offset_to_utf16(utf8_index))
    }
}

struct SpikeTextElement {
    input: Entity<TextInputWindow>,
}

struct MeasuredMultiline {
    lines: Vec<WrappedLine>,
    line_height: Pixels,
    wrap_width: Option<Pixels>,
    size: Size<Pixels>,
}

enum SpikeLayoutState {
    SingleLine,
    Multiline(Rc<RefCell<Option<MeasuredMultiline>>>),
}

enum PrepaintState {
    SingleLine {
        line: Option<Box<ShapedLine>>,
        scroll_x: Pixels,
        cursor: Option<PaintQuad>,
        selection: Option<PaintQuad>,
    },
    Multiline {
        lines: Vec<WrappedLine>,
        line_height: Pixels,
        cursor: Option<PaintQuad>,
        selections: Vec<PaintQuad>,
    },
}

struct DisplaySpec {
    display_text: SharedString,
    runs: Vec<TextRun>,
    accent_color: Rgba,
    selection_color: Rgba,
}

fn build_display_spec(input: &TextInputWindow, style: &TextStyle) -> DisplaySpec {
    let content = &input.content;
    let embedded = input.embedded;
    let masked = input.masked && !input.multiline;

    let placeholder_color: Hsla = if embedded {
        input.theme.text_3.into()
    } else {
        rgb(0x94a3b8).into()
    };
    let accent_color = if embedded {
        input.theme.accent
    } else {
        rgb(0x0f766e)
    };
    let selection_color = if embedded {
        input.theme.accent_soft_2
    } else {
        rgba(0x0f766e33)
    };

    let (display_text, text_color) = if content.is_empty() {
        (input.placeholder.clone(), placeholder_color)
    } else if masked {
        let dots: String = std::iter::repeat_n('•', content.chars().count()).collect();
        (SharedString::from(dots), style.color)
    } else {
        (content.clone(), style.color)
    };

    let base_run = TextRun {
        len: display_text.len(),
        font: style.font(),
        color: text_color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };

    let runs: Vec<TextRun> = if !content.is_empty() {
        if let Some(marked) = input.marked_range.as_ref() {
            let marked_start = input.display_byte_offset(marked.start);
            let marked_end = input.display_byte_offset(marked.end);
            vec![
                TextRun {
                    len: marked_start,
                    ..base_run.clone()
                },
                TextRun {
                    len: marked_end.saturating_sub(marked_start),
                    underline: Some(UnderlineStyle {
                        color: Some(accent_color.into()),
                        thickness: px(1.5),
                        wavy: false,
                    }),
                    ..base_run.clone()
                },
                TextRun {
                    len: display_text.len().saturating_sub(marked_end),
                    ..base_run
                },
            ]
            .into_iter()
            .filter(|r| r.len > 0)
            .collect()
        } else if base_run.len > 0 {
            vec![base_run]
        } else {
            Vec::new()
        }
    } else if base_run.len > 0 {
        vec![base_run]
    } else {
        Vec::new()
    };

    DisplaySpec {
        display_text,
        runs,
        accent_color,
        selection_color,
    }
}

fn wrap_boundary_byte_index(line: &WrappedLine, boundary: WrapBoundary) -> usize {
    line.unwrapped_layout
        .runs
        .get(boundary.run_ix)
        .and_then(|run| run.glyphs.get(boundary.glyph_ix))
        .map(|glyph| glyph.index)
        .unwrap_or(line.len())
}

fn position_for_index_in_wrapped_lines(
    lines: &[WrappedLine],
    index: usize,
    line_height: Pixels,
) -> Option<Point<Pixels>> {
    let mut para_y = px(0.);
    let mut para_start = 0usize;
    for line in lines {
        let para_end = para_start + line.len();
        if index <= para_end {
            let local = index.saturating_sub(para_start);
            let pos = line.position_for_index(local, line_height)?;
            return Some(point(pos.x, para_y + pos.y));
        }
        para_y += line.size(line_height).height;
        para_start = para_end + 1;
    }
    lines.last().and_then(|last| {
        let base_y = para_y - last.size(line_height).height;
        let pos = last.position_for_index(last.len(), line_height)?;
        Some(point(pos.x, base_y + pos.y))
    })
}

fn index_for_position_in_wrapped_lines(
    lines: &[WrappedLine],
    local_pos: Point<Pixels>,
    line_height: Pixels,
    content_len: usize,
) -> usize {
    if lines.is_empty() || content_len == 0 {
        return 0;
    }
    if local_pos.y < px(0.) {
        return 0;
    }
    let line_height = line_height.max(px(1.));
    let mut para_y = px(0.);
    let mut para_start = 0usize;
    for line in lines {
        let para_h = line.size(line_height).height;
        let para_bottom = para_y + para_h;
        if local_pos.y < para_bottom {
            let max_y = (para_h - px(0.5)).max(px(0.));
            let within = point(
                local_pos.x.max(px(0.)),
                (local_pos.y - para_y).clamp(px(0.), max_y),
            );
            let local_ix = match line.closest_index_for_position(within, line_height) {
                Ok(ix) | Err(ix) => ix,
            };
            return (para_start + local_ix).min(content_len);
        }
        para_y = para_bottom;
        para_start += line.len() + 1;
    }
    content_len
}

fn build_multiline_selection_quads(
    lines: &[WrappedLine],
    selected_range: Range<usize>,
    bounds: Bounds<Pixels>,
    line_height: Pixels,
    selection_color: Rgba,
) -> Vec<PaintQuad> {
    let mut quads = Vec::new();
    if selected_range.is_empty() {
        return quads;
    }
    let sel_start = selected_range.start;
    let sel_end = selected_range.end;
    let mut para_y = bounds.top();
    let mut para_start = 0usize;

    for line in lines {
        let para_len = line.len();
        let para_end = para_start + para_len;
        let para_h = line.size(line_height).height;

        if sel_end > para_start && sel_start <= para_end {
            let mut seg_start = 0usize;
            let wrap_count = line.wrap_boundaries.len();
            for seg_ix in 0..=wrap_count {
                let seg_end = if seg_ix < wrap_count {
                    wrap_boundary_byte_index(line, line.wrap_boundaries[seg_ix])
                } else {
                    para_len
                };
                let is_last_seg = seg_ix == wrap_count;
                let doc_seg_start = para_start + seg_start;
                let doc_seg_end = para_start + seg_end;
                let ov_start = sel_start.max(doc_seg_start);
                let ov_end = sel_end.min(doc_seg_end);
                let line_start_x = line.unwrapped_layout.x_for_index(seg_start);
                let y_top = para_y + (seg_ix as f32) * line_height;

                if ov_start < ov_end {
                    let x1 =
                        line.unwrapped_layout.x_for_index(ov_start - para_start) - line_start_x;
                    let mut x2 =
                        line.unwrapped_layout.x_for_index(ov_end - para_start) - line_start_x;
                    if is_last_seg && sel_end > para_end {
                        x2 += px(5.);
                    }
                    let left = (bounds.left() + x1).clamp(bounds.left(), bounds.right());
                    let right = (bounds.left() + x2).clamp(bounds.left(), bounds.right());
                    if right > left {
                        quads.push(fill(
                            Bounds::from_corners(
                                point(left, y_top),
                                point(right, y_top + line_height),
                            ),
                            selection_color,
                        ));
                    }
                } else if is_last_seg && sel_start <= para_end && sel_end > para_end {
                    // 空行或仅跨过行尾 `\n` 时渲染窄选区标记，明确提示换行符已被选中
                    let x1 = line.unwrapped_layout.x_for_index(seg_end) - line_start_x;
                    let left = (bounds.left() + x1).clamp(bounds.left(), bounds.right());
                    let right = (left + px(6.)).min(bounds.right());
                    if right > left {
                        quads.push(fill(
                            Bounds::from_corners(
                                point(left, y_top),
                                point(right, y_top + line_height),
                            ),
                            selection_color,
                        ));
                    }
                }

                seg_start = seg_end;
            }
        }

        para_y += para_h;
        para_start = para_end + 1;
    }

    quads
}

fn nth_char_byte_offset(s: &str, char_index: usize) -> usize {
    s.char_indices()
        .nth(char_index)
        .map(|(byte_idx, _)| byte_idx)
        .unwrap_or(s.len())
}

impl IntoElement for SpikeTextElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for SpikeTextElement {
    type RequestLayoutState = SpikeLayoutState;
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let input = self.input.read(cx);
        let multiline = input.multiline;
        let min_lines = input.min_lines.max(1);

        if !multiline {
            let mut style = Style::default();
            style.size.width = relative(1.).into();
            style.min_size.width = px(0.).into();
            style.size.height = window.line_height().into();
            return (
                window.request_layout(style, [], cx),
                SpikeLayoutState::SingleLine,
            );
        }

        let text_style = window.text_style();
        let spec = build_display_spec(input, &text_style);
        let font_size = text_style.font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();
        let min_height = line_height * (min_lines as f32);

        let measured: Rc<RefCell<Option<MeasuredMultiline>>> = Rc::new(RefCell::new(None));
        let measured_cb = measured.clone();
        let display_text = spec.display_text;
        let runs = spec.runs;

        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.min_size.width = px(0.).into();

        let layout_id = window.request_measured_layout(
            style,
            move |known_dimensions, available_space, window, _cx| {
                let wrap_width = known_dimensions
                    .width
                    .or(match available_space.width {
                        AvailableSpace::Definite(w) => Some(w),
                        _ => None,
                    })
                    .map(|w| w.max(px(1.)));

                if let Some(cached) = measured_cb.borrow().as_ref() {
                    if wrap_width.is_none() || wrap_width == cached.wrap_width {
                        return cached.size;
                    }
                }

                let lines: Vec<WrappedLine> = window
                    .text_system()
                    .shape_text(display_text.clone(), font_size, &runs, wrap_width, None)
                    .map(|sv| sv.into_iter().collect())
                    .unwrap_or_default();

                let mut total_h = px(0.);
                let mut max_w = px(0.);
                for line in &lines {
                    let sz = line.size(line_height);
                    total_h += sz.height;
                    max_w = max_w.max(sz.width).ceil();
                }

                let height = total_h.max(min_height).max(line_height);
                let width = wrap_width.unwrap_or(max_w);
                let measured_size = size(width, height);

                measured_cb.borrow_mut().replace(MeasuredMultiline {
                    lines,
                    line_height,
                    wrap_width,
                    size: measured_size,
                });

                measured_size
            },
        );

        (layout_id, SpikeLayoutState::Multiline(measured))
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let content = input.content.clone();
        let selected_range = input.selected_range.clone();
        let cursor = input.cursor_offset();
        let text_style = window.text_style();
        let font_size = text_style.font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();
        let spec = build_display_spec(input, &text_style);

        match request_layout {
            SpikeLayoutState::Multiline(measured) => {
                let target_wrap = (bounds.size.width > px(1.)).then_some(bounds.size.width);
                let cached = measured.borrow_mut().take();
                let (lines, eff_line_height) = match cached {
                    Some(m) if target_wrap.is_none() || m.wrap_width == target_wrap => {
                        (m.lines, m.line_height)
                    }
                    _ => {
                        let shaped = window
                            .text_system()
                            .shape_text(
                                spec.display_text.clone(),
                                font_size,
                                &spec.runs,
                                target_wrap,
                                None,
                            )
                            .map(|sv| sv.into_iter().collect())
                            .unwrap_or_default();
                        (shaped, line_height)
                    }
                };

                let (selections, cursor_quad) = if content.is_empty() || selected_range.is_empty() {
                    let pos = if content.is_empty() {
                        point(px(0.), px(0.))
                    } else {
                        position_for_index_in_wrapped_lines(&lines, cursor, eff_line_height)
                            .unwrap_or(point(px(0.), px(0.)))
                    };
                    let caret_x = (bounds.left() + pos.x)
                        .clamp(bounds.left(), (bounds.right() - px(1.5)).max(bounds.left()));
                    let caret_quad = fill(
                        Bounds::new(
                            point(caret_x, bounds.top() + pos.y + px(1.)),
                            size(px(1.5), (eff_line_height - px(2.)).max(px(10.))),
                        ),
                        spec.accent_color,
                    );
                    (Vec::new(), Some(caret_quad))
                } else {
                    let quads = build_multiline_selection_quads(
                        &lines,
                        selected_range,
                        bounds,
                        eff_line_height,
                        spec.selection_color,
                    );
                    (quads, None)
                };

                PrepaintState::Multiline {
                    lines,
                    line_height: eff_line_height,
                    cursor: cursor_quad,
                    selections,
                }
            }
            SpikeLayoutState::SingleLine => {
                let prev_scroll_x = input.scroll_x;
                let line =
                    window
                        .text_system()
                        .shape_line(spec.display_text, font_size, &spec.runs, None);

                let cursor_pos = if content.is_empty() {
                    px(0.)
                } else {
                    line.x_for_index(input.display_byte_offset(cursor))
                };

                // 单行内容超出可视宽度时自动水平滚动以保持光标始终可见
                let visible_w = bounds.size.width;
                let caret_margin = px(6.);
                let scroll_x = if content.is_empty()
                    || visible_w <= px(0.)
                    || line.width + caret_margin <= visible_w
                {
                    px(0.)
                } else {
                    let max_scroll = (line.width + caret_margin - visible_w).max(px(0.));
                    let mut sx = prev_scroll_x.clamp(px(0.), max_scroll);
                    if cursor_pos < sx {
                        sx = cursor_pos;
                    } else if cursor_pos > sx + visible_w - caret_margin {
                        sx = (cursor_pos - (visible_w - caret_margin)).max(px(0.));
                    }
                    sx.clamp(px(0.), max_scroll)
                };

                let (selection, cursor_quad) = if content.is_empty() || selected_range.is_empty() {
                    let caret_x = (bounds.left() + cursor_pos - scroll_x)
                        .clamp(bounds.left(), (bounds.right() - px(1.5)).max(bounds.left()));
                    (
                        None,
                        Some(fill(
                            Bounds::new(
                                point(caret_x, bounds.top() + px(1.)),
                                size(
                                    px(1.5),
                                    (bounds.bottom() - bounds.top() - px(2.)).max(px(10.)),
                                ),
                            ),
                            spec.accent_color,
                        )),
                    )
                } else {
                    let x1 = (bounds.left()
                        + line.x_for_index(input.display_byte_offset(selected_range.start))
                        - scroll_x)
                        .clamp(bounds.left(), bounds.right());
                    let x2 = (bounds.left()
                        + line.x_for_index(input.display_byte_offset(selected_range.end))
                        - scroll_x)
                        .clamp(bounds.left(), bounds.right());
                    let sel = (x2 > x1).then(|| {
                        fill(
                            Bounds::from_corners(
                                point(x1, bounds.top()),
                                point(x2, bounds.bottom()),
                            ),
                            spec.selection_color,
                        )
                    });
                    (sel, None)
                };

                PrepaintState::SingleLine {
                    line: Some(Box::new(line)),
                    scroll_x,
                    cursor: cursor_quad,
                    selection,
                }
            }
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );

        match prepaint {
            PrepaintState::SingleLine {
                line,
                scroll_x,
                cursor,
                selection,
            } => {
                let scroll_x = *scroll_x;
                let shaped = *line.take().unwrap();
                let sel_quad = selection.take();
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    if let Some(sel) = sel_quad {
                        window.paint_quad(sel);
                    }
                    let origin = point(bounds.left() - scroll_x, bounds.top());
                    let _ = shaped.paint(origin, window.line_height(), window, cx);
                });

                if focus_handle.is_focused(window) {
                    if let Some(caret) = cursor.take() {
                        window.paint_quad(caret);
                    }
                }

                self.input.update(cx, |input, _cx| {
                    input.last_layout = Some(shaped);
                    input.last_wrapped_lines.clear();
                    input.last_bounds = Some(bounds);
                    input.scroll_x = scroll_x;
                });
            }
            PrepaintState::Multiline {
                lines,
                line_height,
                cursor,
                selections,
            } => {
                let line_height = *line_height;
                for sel in selections.drain(..) {
                    window.paint_quad(sel);
                }

                let mut line_origin = bounds.origin;
                for wrapped in lines.iter() {
                    let _ = wrapped.paint(
                        line_origin,
                        line_height,
                        TextAlign::Left,
                        Some(bounds),
                        window,
                        cx,
                    );
                    line_origin.y += wrapped.size(line_height).height;
                }

                if focus_handle.is_focused(window) {
                    if let Some(caret) = cursor.take() {
                        window.paint_quad(caret);
                    }
                }

                let saved_lines = std::mem::take(lines);
                self.input.update(cx, |input, _cx| {
                    input.last_layout = None;
                    input.last_wrapped_lines = saved_lines;
                    input.last_line_height = line_height;
                    input.last_bounds = Some(bounds);
                    input.scroll_x = px(0.);
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn replacing_ascii_with_ime_text_discards_previous_byte_offsets(cx: &mut TestAppContext) {
        let (input, win) = cx.add_window_view(TextInputWindow::new);
        win.simulate_input("abcdef");
        win.run_until_parked();
        win.update(|window, cx| {
            input.update(cx, |field, cx| {
                let x = field.last_layout.as_ref().unwrap().x_for_index(1);
                assert_eq!(field.content_offset_for_display_x(x), 1);
                field.replace_and_mark_text_in_range(Some(0..6), "中文", None, window, cx);
                let offset = field.content_offset_for_display_x(x);
                assert!(
                    field.text().is_char_boundary(offset),
                    "stale byte offset: {offset}"
                );
                field.replace_text_in_range(None, "😀中", window, cx);
                assert!(field
                    .text()
                    .is_char_boundary(field.content_offset_for_display_x(x)));
            })
        });
    }

    #[gpui::test]
    fn multiline_ime_cancel_invalidates_wrapped_geometry_before_repaint(cx: &mut TestAppContext) {
        let (input, win) = cx.add_window_view(|w, cx| {
            let mut field = TextInputWindow::new(w, cx);
            field.set_multiline(true);
            field.set_text("中文\n第二行", cx);
            field.replace_and_mark_text_in_range(Some(0..2), "abc", None, w, cx);
            field
        });
        win.run_until_parked();
        win.update(|window, cx| {
            input.update(cx, |field, cx| {
                assert!(!field.last_wrapped_lines.is_empty());
                field.replace_text_in_range(None, "", window, cx);
                assert_eq!(field.text(), "中文\n第二行");
                assert!(field.last_wrapped_lines.is_empty());
                assert!(field
                    .bounds_for_range(0..1, window.bounds(), window, cx)
                    .is_none());
            });
        });
    }
}
