//! Task 0.3 / 0.4 文本输入视图：
//! - 使用显式 UTF-16 ↔ UTF-8 索引转换，避免中文与 emoji 代理对导致 panic；
//! - 支持 IME 组合态（`replace_and_mark_text_in_range` / `marked_text_range` / `unmark_text`）；
//! - 通过自定义 `Element` 在 `prepaint` 排版文本、在 `paint` 绘制下划线/光标并注册
//!   `ElementInputHandler`，使 `bounds_for_range` 返回真实像素矩形供平台定位候选窗；
//! - 订阅窗口激活状态并处理 `Backspace` / `Escape`（组合态下 Esc 仅取消组合，不关闭窗口）。

use std::ops::Range;

use gpui::{
    actions, canvas, div, fill, point, prelude::*, px, relative, rgb, rgba, size, App, Bounds,
    Context, CursorStyle, Element, ElementId, ElementInputHandler, Entity, EntityInputHandler,
    EventEmitter, FocusHandle, Focusable, FontWeight, GlobalElementId, IntoElement, KeyBinding,
    LayoutId, PaintQuad, Pixels, Point, Render, ShapedLine, SharedString, Style, Subscription,
    TextRun, UTF16Selection, UnderlineStyle, Window,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::theme::ThemeTokens;

actions!(spike_input, [Backspace, Escape]);

/// 注册 spike 输入框所需最小按键绑定。
pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, Some("SpikeTextInput")),
        KeyBinding::new("escape", Escape, Some("SpikeTextInput")),
    ]);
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
}

/// 单行文本输入框（UTF-16 安全 + IME 组合态 + 激活态监听）。
pub struct TextInputWindow {
    focus_handle: FocusHandle,
    content: SharedString,
    placeholder: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    is_active: bool,
    close_window_on_escape: bool,
    embedded: bool,
    theme: ThemeTokens,
    _activation_subscription: Subscription,
}

impl EventEmitter<TextInputEvent> for TextInputWindow {}

impl TextInputWindow {
    /// 创建视图并抢焦点，监听窗口激活状态，并注册 should-close 处理器。
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle);
        window.on_window_should_close(cx, |_, _cx| true);

        let is_active = window.is_window_active();
        let activation_subscription = cx.observe_window_activation(window, |this, window, cx| {
            this.is_active = window.is_window_active();
            cx.notify();
        });

        Self {
            focus_handle,
            content: SharedString::default(),
            placeholder: SharedString::from("Type or compose IME text (CJK / emoji)..."),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            last_layout: None,
            last_bounds: None,
            is_active,
            close_window_on_escape: true,
            embedded: false,
            theme: ThemeTokens::light(),
            _activation_subscription: activation_subscription,
        }
    }

    /// 配置非组合态下按 Escape 是否直接关闭宿主窗口（主面板内应设为 `false` 并监听 `EscapePressed`）。
    pub fn set_close_window_on_escape(&mut self, enabled: bool) {
        self.close_window_on_escape = enabled;
    }

    /// 启用嵌入式无边框外观（融入外层 Hairline 搜索胶囊，自适应明暗主题）。
    pub fn set_embedded(&mut self, embedded: bool) {
        self.embedded = embedded;
    }

    /// 同步当前明暗主题令牌（在宿主渲染前同步，仅主题明暗变化时刷新）。
    pub fn sync_theme(&mut self, theme: ThemeTokens) {
        self.theme = theme;
    }

    /// 更新搜索框占位提示文案。
    pub fn set_placeholder(&mut self, placeholder: impl Into<SharedString>) {
        self.placeholder = placeholder.into();
    }

    /// 是否存在非空文本选区（用于放行搜索框内 `Ctrl/Cmd+C`）。
    pub fn has_selection(&self) -> bool {
        !self.selected_range.is_empty()
    }

    /// 编程式更新文本（不触发 `Changed` 事件，防止 Escape 清空时递归查询）。
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let len = text.len();
        self.content = text.to_string().into();
        self.selected_range = len..len;
        self.selection_reversed = false;
        self.marked_range = None;
        cx.notify();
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
        self.is_active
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

    fn on_backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() && self.marked_range.is_none() {
            let prev = self.previous_boundary(self.cursor_offset());
            self.selected_range = prev..self.cursor_offset();
            self.selection_reversed = false;
        }
        self.replace_text_in_range(None, "", window, cx);
    }

    fn on_escape(&mut self, _: &Escape, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_composing() {
            self.replace_text_in_range(None, "", window, cx);
        } else if self.close_window_on_escape {
            window.remove_window();
        } else {
            cx.emit(TextInputEvent::EscapePressed);
        }
    }
}

impl Focusable for TextInputWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TextInputWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        if self.embedded {
            return div()
                .w_full()
                .key_context("SpikeTextInput")
                .track_focus(&self.focus_handle)
                .cursor(CursorStyle::IBeam)
                .on_action(cx.listener(Self::on_backspace))
                .on_action(cx.listener(Self::on_escape))
                .text_size(px(13.5))
                .line_height(px(20.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(self.theme.text_1)
                .child(SpikeTextElement { input: entity })
                .child(canvas(|_b, _w, _c| (), |_b, _s, _w, _c| ()));
        }

        div()
            .w_full()
            .key_context("SpikeTextInput")
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::on_backspace))
            .on_action(cx.listener(Self::on_escape))
            .rounded(px(6.))
            .border_1()
            .border_color(if self.is_active {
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

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
        self.content = next.into();
        self.selected_range = cursor..cursor;
        self.selection_reversed = false;
        self.marked_range = None;
        cx.notify();
        cx.emit(TextInputEvent::Changed(self.content.to_string()));
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());

        let mut next = String::with_capacity(self.content.len() + new_text.len());
        next.push_str(&self.content[..range.start]);
        next.push_str(new_text);
        next.push_str(&self.content[range.end..]);

        self.content = next.into();
        if !new_text.is_empty() {
            self.marked_range = Some(range.start..range.start + new_text.len());
        } else {
            self.marked_range = None;
        }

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
        let last_layout = self.last_layout.as_ref()?;
        let range = self.range_from_utf16(&range_utf16);
        Some(Bounds::from_corners(
            point(
                element_bounds.left() + last_layout.x_for_index(range.start),
                element_bounds.top(),
            ),
            point(
                element_bounds.left() + last_layout.x_for_index(range.end),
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
        let line_point = self.last_bounds?.localize(&point)?;
        let last_layout = self.last_layout.as_ref()?;
        if last_layout.text.as_ref() != self.content.as_ref() {
            return None;
        }
        let utf8_index = last_layout.index_for_x(point.x - line_point.x)?;
        Some(self.offset_to_utf16(utf8_index))
    }
}

struct SpikeTextElement {
    input: Entity<TextInputWindow>,
}

struct PrepaintState {
    line: Option<ShapedLine>,
    cursor: Option<PaintQuad>,
    selection: Option<PaintQuad>,
}

impl IntoElement for SpikeTextElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for SpikeTextElement {
    type RequestLayoutState = ();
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
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = window.line_height().into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let content = input.content.clone();
        let selected_range = input.selected_range.clone();
        let cursor = input.cursor_offset();
        let style = window.text_style();
        let theme = input.theme;
        let embedded = input.embedded;

        let placeholder_color = if embedded {
            theme.text_3.into()
        } else {
            rgb(0x94a3b8).into()
        };
        let accent_color = if embedded {
            theme.accent
        } else {
            rgb(0x0f766e)
        };
        let selection_color = if embedded {
            theme.accent_soft_2
        } else {
            rgba(0x0f766e33)
        };

        let (display_text, text_color) = if content.is_empty() {
            (input.placeholder.clone(), placeholder_color)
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

        let runs = if !content.is_empty() {
            if let Some(marked) = input.marked_range.as_ref() {
                vec![
                    TextRun {
                        len: marked.start,
                        ..base_run.clone()
                    },
                    TextRun {
                        len: marked.end.saturating_sub(marked.start),
                        underline: Some(UnderlineStyle {
                            color: Some(accent_color.into()),
                            thickness: px(1.5),
                            wavy: false,
                        }),
                        ..base_run.clone()
                    },
                    TextRun {
                        len: display_text.len().saturating_sub(marked.end),
                        ..base_run
                    },
                ]
                .into_iter()
                .filter(|r| r.len > 0)
                .collect()
            } else {
                vec![base_run]
            }
        } else {
            vec![base_run]
        };

        let font_size = style.font_size.to_pixels(window.rem_size());
        let line = window
            .text_system()
            .shape_line(display_text, font_size, &runs, None);

        let cursor_pos = if content.is_empty() {
            px(0.)
        } else {
            line.x_for_index(cursor)
        };

        let (selection, cursor_quad) = if content.is_empty() || selected_range.is_empty() {
            (
                None,
                Some(fill(
                    Bounds::new(
                        point(bounds.left() + cursor_pos, bounds.top() + px(1.)),
                        size(
                            px(1.5),
                            (bounds.bottom() - bounds.top() - px(2.)).max(px(10.)),
                        ),
                    ),
                    accent_color,
                )),
            )
        } else {
            (
                Some(fill(
                    Bounds::from_corners(
                        point(
                            bounds.left() + line.x_for_index(selected_range.start),
                            bounds.top(),
                        ),
                        point(
                            bounds.left() + line.x_for_index(selected_range.end),
                            bounds.bottom(),
                        ),
                    ),
                    selection_color,
                )),
                None,
            )
        };

        PrepaintState {
            line: Some(line),
            cursor: cursor_quad,
            selection,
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
        if let Some(selection) = prepaint.selection.take() {
            window.paint_quad(selection);
        }
        let line = prepaint.line.take().unwrap();
        let _ = line.paint(bounds.origin, window.line_height(), window, cx);

        if focus_handle.is_focused(window) {
            if let Some(cursor) = prepaint.cursor.take() {
                window.paint_quad(cursor);
            }
        }

        self.input.update(cx, |input, _cx| {
            input.last_layout = Some(line);
            input.last_bounds = Some(bounds);
        });
    }
}
