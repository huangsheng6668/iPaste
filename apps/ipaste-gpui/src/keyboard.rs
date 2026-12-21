//! 面板纯键盘决策表（对齐 `src/composables/panelKeymap.ts`，无动作快捷键）。
//!
//! 优先级规则：
//! 1. IME 组合态（`is_composing == true`）绝对优先：不消费任何面板命令，全部交由输入法；
//! 2. `Ctrl/Cmd+1..9` 分类直跳在搜索框聚焦时依然生效（0=历史，1..8=可见分类，无动作空洞）；
//! 3. 搜索框内存在选区时 `Ctrl/Cmd+C` 不拦截，交由输入框复制选区文本；
//! 4. `Escape` 优先清空搜索词，空搜索时才隐藏面板；
//! 5. `E` 与 `Ctrl/Cmd+K` 等已退役“动作”快捷键不再派发任何命令。

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyEvent {
    pub key: String,
    pub ctrl: bool,
    pub meta: bool,
    pub alt: bool,
    pub shift: bool,
}

impl KeyEvent {
    pub fn new(key: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            ctrl: false,
            meta: false,
            alt: false,
            shift: false,
        }
    }

    pub fn with_primary(mut self, is_macos: bool) -> Self {
        if is_macos {
            self.meta = true;
        } else {
            self.ctrl = true;
        }
        self
    }

    pub fn with_shift(mut self) -> Self {
        self.shift = true;
        self
    }

    pub fn has_primary_modifier(&self) -> bool {
        self.ctrl || self.meta
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PanelContext {
    pub is_search_target: bool,
    pub has_search_query: bool,
    pub has_search_selection: bool,
    pub is_composing: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelCommand {
    Move { delta: i32 },
    PageMove { delta: i32 },
    Activate,
    Copy,
    Delete,
    OpenViewer,
    ToggleType { delta: i32 },
    CycleCategory { delta: i32 },
    SelectCategoryIndex { index: usize },
    FocusSearch,
    Escape,
    Noop,
}

/// `Ctrl/Cmd+1..9` 分类直跳（0 = 历史，1..=8 = 可见分类，无已移除的“动作”空洞）。
pub fn command_for_category_shortcut(event: &KeyEvent, ctx: PanelContext) -> Option<PanelCommand> {
    if ctx.is_composing || !event.has_primary_modifier() || event.alt {
        return None;
    }
    let bytes = event.key.as_bytes();
    if bytes.len() == 1 && (b'1'..=b'9').contains(&bytes[0]) {
        let index = (bytes[0] - b'1') as usize;
        return Some(PanelCommand::SelectCategoryIndex { index });
    }
    None
}

/// 面板主键位表：返回 `None` 表示不消费（交由输入框/IME/系统默认处理）。
pub fn command_for(event: &KeyEvent, ctx: PanelContext) -> Option<PanelCommand> {
    // IME 组合态最高优先级：绝不拦截 Enter / Space / Escape / 方向键 / 快捷键
    if ctx.is_composing {
        return None;
    }

    if let Some(cat_cmd) = command_for_category_shortcut(event, ctx) {
        return Some(cat_cmd);
    }

    let key_lower = event.key.to_ascii_lowercase();

    // Ctrl/Cmd+F：聚焦搜索
    if event.has_primary_modifier() && !event.alt && !event.shift && key_lower == "f" {
        return Some(PanelCommand::FocusSearch);
    }

    // Ctrl/Cmd+G / Shift+Ctrl/Cmd+G：循环切换历史类型筛选
    if event.has_primary_modifier() && !event.alt && key_lower == "g" {
        return Some(PanelCommand::ToggleType {
            delta: if event.shift { -1 } else { 1 },
        });
    }

    // Ctrl/Cmd+C：搜索框内有选区时放行给文本选区复制
    if event.has_primary_modifier() && !event.alt && !event.shift && key_lower == "c" {
        if ctx.is_search_target && ctx.has_search_selection {
            return None;
        }
        return Some(PanelCommand::Copy);
    }

    // Tab / Shift+Tab：循环切换分类
    if key_lower == "tab" {
        return Some(PanelCommand::CycleCategory {
            delta: if event.shift { -1 } else { 1 },
        });
    }

    // Escape：清空搜索优先，否则隐藏面板（由 reducer 依据 has_search_query 决策）
    if key_lower == "escape" || key_lower == "esc" {
        return Some(PanelCommand::Escape);
    }

    // Enter：激活/粘贴选中条目
    if key_lower == "enter" || key_lower == "return" {
        return Some(PanelCommand::Activate);
    }

    // Space：打开查看器（搜索框内不生效）
    if event.key == " " || key_lower == "space" || key_lower == "spacebar" {
        return if ctx.is_search_target {
            None
        } else {
            Some(PanelCommand::OpenViewer)
        };
    }

    // Backspace / Delete：删除选中条目（仅当搜索框聚焦且存在搜索文本时交由搜索框退格）
    if key_lower == "backspace" || key_lower == "delete" {
        return if ctx.is_search_target && ctx.has_search_query {
            None
        } else {
            Some(PanelCommand::Delete)
        };
    }

    // 方向键与翻页键：搜索框内仅接管上下与 PageUp/PageDown，左右放行给光标移动
    match key_lower.as_str() {
        "arrowdown" | "down" => Some(PanelCommand::Move { delta: 1 }),
        "arrowup" | "up" => Some(PanelCommand::Move { delta: -1 }),
        "pagedown" | "page_down" => Some(PanelCommand::PageMove { delta: 1 }),
        "pageup" | "page_up" => Some(PanelCommand::PageMove { delta: -1 }),
        "arrowright" | "right" => {
            if ctx.is_search_target {
                None
            } else {
                Some(PanelCommand::Move { delta: 1 })
            }
        }
        "arrowleft" | "left" => {
            if ctx.is_search_target {
                None
            } else {
                Some(PanelCommand::Move { delta: -1 })
            }
        }
        // 已退役的动作快捷键（Ctrl/Cmd+K, E）均返回 None
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primary_shortcuts_match_platform() {
        let ctx = PanelContext::default();
        for is_macos in [false, true] {
            assert_eq!(
                command_for(&KeyEvent::new("f").with_primary(is_macos), ctx),
                Some(PanelCommand::FocusSearch)
            );
            assert_eq!(
                command_for(&KeyEvent::new("g").with_primary(is_macos), ctx),
                Some(PanelCommand::ToggleType { delta: 1 })
            );
            assert_eq!(
                command_for(&KeyEvent::new("g").with_primary(is_macos).with_shift(), ctx),
                Some(PanelCommand::ToggleType { delta: -1 })
            );
            assert_eq!(
                command_for(&KeyEvent::new("c").with_primary(is_macos), ctx),
                Some(PanelCommand::Copy)
            );
            // 已退役动作快捷键 Ctrl/Cmd+K 与 E 不再派发任何命令
            assert_eq!(
                command_for(&KeyEvent::new("k").with_primary(is_macos), ctx),
                None
            );
            assert_eq!(command_for(&KeyEvent::new("e"), ctx), None);
        }
    }

    #[test]
    fn search_selection_copy_is_not_intercepted() {
        let ctx = PanelContext {
            is_search_target: true,
            has_search_query: true,
            has_search_selection: true,
            is_composing: false,
        };
        assert_eq!(
            command_for(&KeyEvent::new("c").with_primary(false), ctx),
            None
        );

        let no_sel = PanelContext {
            has_search_selection: false,
            ..ctx
        };
        assert_eq!(
            command_for(&KeyEvent::new("c").with_primary(false), no_sel),
            Some(PanelCommand::Copy)
        );
    }

    #[test]
    fn ime_composition_consumes_no_panel_command() {
        let ctx = PanelContext {
            is_search_target: true,
            has_search_query: true,
            has_search_selection: false,
            is_composing: true,
        };
        for ev in [
            KeyEvent::new("Enter"),
            KeyEvent::new("Escape"),
            KeyEvent::new(" "),
            KeyEvent::new("ArrowDown"),
            KeyEvent::new("Tab"),
            KeyEvent::new("1").with_primary(false),
            KeyEvent::new("f").with_primary(true),
        ] {
            assert_eq!(
                command_for(&ev, ctx),
                None,
                "IME 组合期间不得拦截 {:?}",
                ev.key
            );
        }
    }

    #[test]
    fn arrows_cycle_visible_results() {
        let list_ctx = PanelContext::default();
        assert_eq!(
            command_for(&KeyEvent::new("ArrowDown"), list_ctx),
            Some(PanelCommand::Move { delta: 1 })
        );
        assert_eq!(
            command_for(&KeyEvent::new("ArrowUp"), list_ctx),
            Some(PanelCommand::Move { delta: -1 })
        );
        assert_eq!(
            command_for(&KeyEvent::new("ArrowRight"), list_ctx),
            Some(PanelCommand::Move { delta: 1 })
        );
        assert_eq!(
            command_for(&KeyEvent::new("ArrowLeft"), list_ctx),
            Some(PanelCommand::Move { delta: -1 })
        );

        let search_ctx = PanelContext {
            is_search_target: true,
            ..Default::default()
        };
        assert_eq!(
            command_for(&KeyEvent::new("ArrowDown"), search_ctx),
            Some(PanelCommand::Move { delta: 1 })
        );
        assert_eq!(command_for(&KeyEvent::new("ArrowLeft"), search_ctx), None);
        assert_eq!(command_for(&KeyEvent::new("ArrowRight"), search_ctx), None);
    }

    #[test]
    fn category_numbers_skip_removed_actions() {
        let ctx = PanelContext {
            is_search_target: true,
            ..Default::default()
        };
        assert_eq!(
            command_for(&KeyEvent::new("1").with_primary(false), ctx),
            Some(PanelCommand::SelectCategoryIndex { index: 0 })
        );
        assert_eq!(
            command_for(&KeyEvent::new("2").with_primary(false), ctx),
            Some(PanelCommand::SelectCategoryIndex { index: 1 })
        );
        assert_eq!(
            command_for(&KeyEvent::new("9").with_primary(true), ctx),
            Some(PanelCommand::SelectCategoryIndex { index: 8 })
        );
    }

    #[test]
    fn escape_clears_search_first() {
        let ctx = PanelContext {
            is_search_target: true,
            has_search_query: true,
            has_search_selection: false,
            is_composing: false,
        };
        assert_eq!(
            command_for(&KeyEvent::new("Escape"), ctx),
            Some(PanelCommand::Escape)
        );
    }

    #[test]
    fn backspace_and_delete_remove_selected_when_search_empty_or_unfocused() {
        let empty_search = PanelContext {
            is_search_target: true,
            has_search_query: false,
            has_search_selection: false,
            is_composing: false,
        };
        assert_eq!(
            command_for(&KeyEvent::new("Backspace"), empty_search),
            Some(PanelCommand::Delete)
        );
        assert_eq!(
            command_for(&KeyEvent::new("Delete"), empty_search),
            Some(PanelCommand::Delete)
        );

        let typing_search = PanelContext {
            is_search_target: true,
            has_search_query: true,
            has_search_selection: false,
            is_composing: false,
        };
        assert_eq!(
            command_for(&KeyEvent::new("Backspace"), typing_search),
            None
        );
        assert_eq!(command_for(&KeyEvent::new("Delete"), typing_search), None);

        let list_focus = PanelContext::default();
        assert_eq!(
            command_for(&KeyEvent::new("Backspace"), list_focus),
            Some(PanelCommand::Delete)
        );
    }

    #[test]
    fn page_up_and_page_down_dispatch_page_move_unless_composing() {
        let list_ctx = PanelContext::default();
        assert_eq!(
            command_for(&KeyEvent::new("pagedown"), list_ctx),
            Some(PanelCommand::PageMove { delta: 1 })
        );
        assert_eq!(
            command_for(&KeyEvent::new("pageup"), list_ctx),
            Some(PanelCommand::PageMove { delta: -1 })
        );

        let search_ctx = PanelContext {
            is_search_target: true,
            ..Default::default()
        };
        assert_eq!(
            command_for(&KeyEvent::new("PageDown"), search_ctx),
            Some(PanelCommand::PageMove { delta: 1 })
        );
        assert_eq!(
            command_for(&KeyEvent::new("PageUp"), search_ctx),
            Some(PanelCommand::PageMove { delta: -1 })
        );

        let composing_ctx = PanelContext {
            is_search_target: true,
            is_composing: true,
            ..Default::default()
        };
        assert_eq!(command_for(&KeyEvent::new("pagedown"), composing_ctx), None);
        assert_eq!(command_for(&KeyEvent::new("pageup"), composing_ctx), None);
    }
}
