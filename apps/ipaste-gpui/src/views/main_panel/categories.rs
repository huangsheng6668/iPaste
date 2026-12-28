//! 主面板内的分类选择、管理与名称编辑页。
use gpui::{div, prelude::*, px, App, Entity, FontWeight, MouseButton, ScrollHandle, Window};
use ipaste_core::model::Category;
use ipaste_core::store::categories::ClipVersion;

use crate::format::{primary_mod_label, rgba_from_hex};
use crate::text_input::TextInputWindow;
use crate::theme::ThemeTokens;

use super::toast::render_error_banner;

pub(crate) const COLORS: [&str; 7] = [
    "#0F766E", "#0284C7", "#4F46E5", "#9333EA", "#DB2777", "#DC2626", "#D97706",
];

#[derive(Clone)]
pub(crate) enum CategoryAction {
    Manage,
    Save,
    Remove,
    Select(Option<String>),
    New,
    Edit(String),
    Move(String, i32),
    Color(&'static str),
    Submit,
    Cancel,
}

pub(crate) struct Editor {
    pub original: Option<Category>,
    pub color: String,
}

#[derive(Default)]
pub(crate) struct CategoryPage {
    pub source: Option<ClipVersion>,
    pub cursor: Option<String>,
    pub editor: Option<Editor>,
    pub scroll: ScrollHandle,
    pub error: Option<String>,
}

pub(crate) fn button(
    selector: impl Into<String>,
    label: &'static str,
    primary: bool,
    theme: ThemeTokens,
    action: CategoryAction,
    on_action: impl Fn(CategoryAction, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let selector = selector.into();
    div()
        .debug_selector(move || selector.clone())
        .h(px(26.))
        .px(px(8.))
        .rounded(px(7.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .bg(if primary {
            theme.accent_soft
        } else {
            theme.surface_inset
        })
        .text_color(if primary {
            theme.accent_strong
        } else {
            theme.text_2
        })
        .hover(move |s| {
            s.bg(if primary {
                theme.accent_soft_2
            } else {
                theme.surface_hover
            })
        })
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            on_action(action.clone(), window, cx);
        })
        .child(label)
}

pub(crate) fn render_categories(
    page: &CategoryPage,
    categories: &[Category],
    input: Entity<TextInputWindow>,
    busy: bool,
    zh: bool,
    theme: ThemeTokens,
    on_action: impl Fn(CategoryAction, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    use CategoryAction as Action;
    let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
    let saving = page.source.is_some();
    let title = match &page.editor {
        Some(editor) if editor.original.is_some() => tr("编辑分类", "Edit category"),
        Some(_) if saving => tr("新建分类并保存快照", "Create and save a copy"),
        Some(_) => tr("新建分类", "New category"),
        None if saving => tr("将快照保存到", "Save a copy to"),
        None => tr("管理分类", "Categories"),
    };
    let mut body = div()
        .size_full()
        .flex()
        .flex_col()
        .p(px(16.))
        .gap(px(12.))
        .bg(theme.surface)
        .text_color(theme.text_1)
        .text_size(px(13.))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(16.))
                        .child(title),
                )
                .when(page.editor.is_none(), |row| {
                    row.child(button(
                        "category-new",
                        tr("+ 新建", "+ New"),
                        true,
                        theme,
                        Action::New,
                        on_action.clone(),
                    ))
                })
                .child(button(
                    "category-cancel",
                    tr("返回", "Back"),
                    false,
                    theme,
                    Action::Cancel,
                    on_action.clone(),
                )),
        )
        .when_some(page.error.as_deref(), |el, error| {
            el.child(
                div()
                    .debug_selector(|| "category-error".into())
                    .child(render_error_banner(Some(error), theme)),
            )
        });
    if let Some(editor) = &page.editor {
        let submit = if saving {
            tr("新建并保存", "Create and save")
        } else {
            tr("保存", "Save")
        };
        body = body
            .child(tr(
                "分类名称（最多 40 个字符）",
                "Category name (up to 40 characters)",
            ))
            .child(
                div()
                    .debug_selector(|| "category-name".into())
                    .w_full()
                    .h(px(38.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme.border_accent)
                    .bg(theme.surface_inset)
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .child(input),
            )
            .child(tr("标签颜色", "Tab color"))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .children(COLORS.iter().enumerate().map(|(i, &color)| {
                        let handle = on_action.clone();
                        let active = editor.color.eq_ignore_ascii_case(color);
                        div()
                            .debug_selector(move || format!("category-color-{i}"))
                            .rounded_full()
                            .size(px(28.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .border_2()
                            .border_color(if active { theme.text_1 } else { theme.surface })
                            .cursor_pointer()
                            .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                                cx.stop_propagation();
                                handle(Action::Color(color), w, cx)
                            })
                            .child(
                                div()
                                    .rounded_full()
                                    .size(px(18.))
                                    .bg(rgba_from_hex(color).unwrap_or(theme.accent)),
                            )
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_color(theme.text_3).text_size(px(11.)).child(tr(
                        "Tab 切换颜色 · Enter 保存",
                        "Tab for color · Enter to save",
                    )))
                    .child(button(
                        "category-submit",
                        submit,
                        true,
                        theme,
                        Action::Submit,
                        on_action,
                    )),
            );
    } else {
        let shortcut = primary_mod_label();
        let hints = if saving {
            tr(
                "↑ ↓ 选择分类 · Enter 保存独立快照",
                "↑ ↓ Select · Enter to save a copy",
            )
            .to_string()
        } else if zh {
            format!("Enter 打开 · E 编辑 · {shortcut}+↑ ↓ 调整顺序")
        } else {
            format!("Enter to open · E to edit · {shortcut}+↑ ↓ to reorder")
        };
        let rows = categories.iter().enumerate().map(|(i, category)| {
            let id = category.id.clone();
            let active = page.cursor.as_ref() == Some(&id);
            let choose = on_action.clone();
            let selected = id.clone();
            div()
                .w_full()
                .flex()
                .flex_shrink_0()
                .h(px(42.))
                .rounded(px(8.))
                .px(px(8.))
                .gap(px(6.))
                .items_center()
                .when(active, |row| row.bg(theme.row_selected))
                .hover(|s| s.bg(theme.surface_hover))
                .child(
                    div()
                        .debug_selector(move || format!("category-choice-{i}"))
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .cursor_pointer()
                        .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                            choose(Action::Select(Some(selected.clone())), w, cx)
                        })
                        .child(
                            div()
                                .size(px(9.))
                                .flex_shrink_0()
                                .rounded_full()
                                .bg(rgba_from_hex(&category.color).unwrap_or(theme.accent)),
                        )
                        .child(div().min_w_0().truncate().child(category.name.clone())),
                )
                .when(!saving, |row| {
                    row.when(i > 0, |r| {
                        r.child(button(
                            format!("category-up-{i}"),
                            "↑",
                            false,
                            theme,
                            Action::Move(id.clone(), -1),
                            on_action.clone(),
                        ))
                    })
                    .when(i + 1 < categories.len(), |r| {
                        r.child(button(
                            format!("category-down-{i}"),
                            "↓",
                            false,
                            theme,
                            Action::Move(id.clone(), 1),
                            on_action.clone(),
                        ))
                    })
                    .child(button(
                        format!("category-edit-{i}"),
                        tr("编辑", "Edit"),
                        false,
                        theme,
                        Action::Edit(id),
                        on_action.clone(),
                    ))
                })
        });
        body = body
            .child(
                div()
                    .id("category-choices")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .track_scroll(&page.scroll)
                    .children(rows)
                    .when(categories.is_empty(), |el| {
                        el.child(tr(
                            "还没有分类，点击「新建」添加。",
                            "Choose New to add your first category.",
                        ))
                    }),
            )
            .child(
                div()
                    .text_color(theme.text_3)
                    .text_size(px(12.))
                    .child(hints),
            );
    }
    body.when(busy, |el| el.opacity(0.7).child(tr("正在保存…", "Saving…")))
}
