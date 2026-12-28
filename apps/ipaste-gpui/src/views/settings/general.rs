//! 设置：通用分组（Hairline Ledger 分组项 + 可交互分段控件：主题 / 布局 / 语言 / 默认行为）。

use gpui::{
    div, prelude::*, px, transparent_black, App, Entity, FontWeight, IntoElement, MouseButton,
    Window,
};
use ipaste_core::model::{AppSettings, Language, PanelLayout, PanelOpenBehavior};

use crate::assets::icon;
use crate::i18n::PrimaryUiStrings;
use crate::text_input::TextInputWindow;
use crate::theme::{mono_font_family, ThemeMode, ThemeTokens, CARD_RADIUS, CONTROL_RADIUS};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeneralAction {
    LoginItem(Option<bool>),
    SetThemeMode(ThemeMode),
    SetLayout(PanelLayout),
    SetLanguage(Language),
    SetOpenBehavior(PanelOpenBehavior),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginItem {
    Unavailable,
    Updating,
    Enabled(bool),
    Failed,
}

pub fn render_general_section(
    settings: &AppSettings,
    theme_mode: ThemeMode,
    login: LoginItem,
    feedback: Option<&(bool, String)>,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
    on_action: impl Fn(GeneralAction, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let zh = matches!(settings.language, Language::System | Language::ZhCn);

    let on_t_sys = on_action.clone();
    let on_t_light = on_action.clone();
    let on_t_dark = on_action.clone();
    let on_l_top = on_action.clone();
    let on_l_side = on_action.clone();
    let on_lang_zh = on_action.clone();
    let on_lang_en = on_action.clone();
    let on_lang_ja = on_action.clone();
    let on_beh_hist = on_action.clone();
    let on_beh_last = on_action.clone();

    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(section_header(
            strings.settings_general,
            if zh {
                "自定义界面外观、面板宽度与默认打开方式"
            } else {
                "Customize appearance, panel layout, language, and startup focus"
            },
            theme,
        ))
        .child(
            settings_card(theme)
                .child(setting_row(
                    if zh { "界面主题" } else { "Appearance" },
                    if zh {
                        "切换浅色、深色或自动跟随系统主题"
                    } else {
                        "Follow OS theme or pick Light / Dark explicitly"
                    },
                    segmented_track(theme)
                        .child(segmented_btn(
                            if zh { "跟随系统" } else { "System" },
                            theme_mode == ThemeMode::System,
                            theme,
                            move |w, cx| {
                                on_t_sys(GeneralAction::SetThemeMode(ThemeMode::System), w, cx);
                            },
                        ))
                        .child(segmented_btn(
                            if zh { "浅色" } else { "Light" },
                            theme_mode == ThemeMode::Light,
                            theme,
                            move |w, cx| {
                                on_t_light(GeneralAction::SetThemeMode(ThemeMode::Light), w, cx);
                            },
                        ))
                        .child(segmented_btn(
                            if zh { "深色" } else { "Dark" },
                            theme_mode == ThemeMode::Dark,
                            theme,
                            move |w, cx| {
                                on_t_dark(GeneralAction::SetThemeMode(ThemeMode::Dark), w, cx);
                            },
                        )),
                    true,
                    theme,
                ))
                .child(setting_row(
                    if zh { "面板布局" } else { "Panel Layout" },
                    if zh {
                        "紧凑模式（560px）或宽屏双栏（720px）"
                    } else {
                        "Compact 560px split or wide 720px workspace"
                    },
                    segmented_track(theme)
                        .child(segmented_btn(
                            if zh { "紧凑" } else { "Compact" },
                            settings.panel_layout == PanelLayout::Top,
                            theme,
                            move |w, cx| {
                                on_l_top(GeneralAction::SetLayout(PanelLayout::Top), w, cx);
                            },
                        ))
                        .child(segmented_btn(
                            if zh { "宽屏" } else { "Wide" },
                            settings.panel_layout == PanelLayout::Side,
                            theme,
                            move |w, cx| {
                                on_l_side(GeneralAction::SetLayout(PanelLayout::Side), w, cx);
                            },
                        )),
                    true,
                    theme,
                ))
                .child(setting_row(
                    if zh { "界面语言" } else { "Language" },
                    if zh {
                        "立即切换桌面界面显示语言"
                    } else {
                        "Switch display language immediately"
                    },
                    segmented_track(theme)
                        .child(segmented_btn(
                            "中文",
                            matches!(settings.language, Language::System | Language::ZhCn),
                            theme,
                            move |w, cx| {
                                on_lang_zh(GeneralAction::SetLanguage(Language::ZhCn), w, cx);
                            },
                        ))
                        .child(segmented_btn(
                            "EN",
                            settings.language == Language::En,
                            theme,
                            move |w, cx| {
                                on_lang_en(GeneralAction::SetLanguage(Language::En), w, cx);
                            },
                        ))
                        .child(segmented_btn(
                            "日本語",
                            settings.language == Language::Ja,
                            theme,
                            move |w, cx| {
                                on_lang_ja(GeneralAction::SetLanguage(Language::Ja), w, cx);
                            },
                        )),
                    true,
                    theme,
                ))
                .child(setting_row(
                    if zh {
                        "唤起默认页签"
                    } else {
                        "Open Behavior"
                    },
                    if zh {
                        "每次唤出主面板时默认定位的集合"
                    } else {
                        "Collection shown when opening the panel"
                    },
                    segmented_track(theme)
                        .child(segmented_btn(
                            if zh { "历史" } else { "History" },
                            settings.panel_open_behavior == PanelOpenBehavior::History,
                            theme,
                            move |w, cx| {
                                on_beh_hist(
                                    GeneralAction::SetOpenBehavior(PanelOpenBehavior::History),
                                    w,
                                    cx,
                                );
                            },
                        ))
                        .child(segmented_btn(
                            if zh { "记忆上次" } else { "Last Used" },
                            settings.panel_open_behavior == PanelOpenBehavior::LastSelected,
                            theme,
                            move |w, cx| {
                                on_beh_last(
                                    GeneralAction::SetOpenBehavior(PanelOpenBehavior::LastSelected),
                                    w,
                                    cx,
                                );
                            },
                        )),
                    login != LoginItem::Unavailable,
                    theme,
                ))
                .when(login != LoginItem::Unavailable, |card| {
                    let tr = |cn: &'static str, en: &'static str| if zh { cn } else { en };
                    let (label, desc, action) = match login {
                        LoginItem::Enabled(true) => (
                            tr("关闭", "Disable"),
                            tr("已开启，登录后在托盘运行", "Enabled. Starts in the tray."),
                            Some(Some(false)),
                        ),
                        LoginItem::Enabled(false) => (
                            tr("开启", "Enable"),
                            tr(
                                "已关闭，登录后不会自动启动",
                                "Disabled. Start iPaste manually.",
                            ),
                            Some(Some(true)),
                        ),
                        LoginItem::Updating => (
                            tr("请稍候…", "Working…"),
                            tr("正在核对系统设置", "Checking system settings"),
                            None,
                        ),
                        LoginItem::Failed => (
                            tr("重试", "Retry"),
                            tr(
                                "系统未确认登录启动状态，请重试",
                                "Could not verify this setting. Try again.",
                            ),
                            Some(None),
                        ),
                        LoginItem::Unavailable => unreachable!(),
                    };
                    let control = div()
                        .id("login-item")
                        .debug_selector(|| "settings-autostart".into())
                        .rounded(px(6.))
                        .px(px(12.))
                        .py(px(6.))
                        .border_1()
                        .text_size(px(12.))
                        .text_color(theme.accent_strong)
                        .bg(theme.accent_soft)
                        .border_color(theme.border_accent)
                        .when_some(action, |button, requested| {
                            let click = on_action.clone();
                            button
                                .tab_index(1)
                                .cursor_pointer()
                                .focus(|s| s.border_color(theme.accent))
                                .hover(|s| s.bg(theme.accent_soft_2))
                                .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                                    cx.stop_propagation();
                                    click(GeneralAction::LoginItem(requested), w, cx);
                                })
                                .on_key_down(move |ev, w, cx| {
                                    if matches!(ev.keystroke.key.as_str(), "enter" | "space" | " ")
                                    {
                                        cx.stop_propagation();
                                        on_action(GeneralAction::LoginItem(requested), w, cx);
                                    }
                                })
                        })
                        .child(label);
                    card.child(setting_row(
                        tr("登录时启动", "Start at login"),
                        desc,
                        control,
                        false,
                        theme,
                    ))
                }),
        )
        .child(feedback_banner(feedback, theme))
}

pub(super) fn section_header(title: &str, subtitle: &str, theme: ThemeTokens) -> impl IntoElement {
    div()
        .pb(px(10.))
        .border_b_1()
        .border_color(theme.border_hairline)
        .flex()
        .flex_col()
        .gap(px(3.))
        .child(
            div()
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_1)
                .child(title.to_string()),
        )
        .child(
            div()
                .text_size(px(12.))
                .text_color(theme.text_3)
                .child(subtitle.to_string()),
        )
}

pub(super) fn settings_card(theme: ThemeTokens) -> gpui::Div {
    div()
        .w_full()
        .rounded(px(CARD_RADIUS))
        .border_1()
        .border_color(theme.border_hairline)
        .bg(theme.surface)
        .flex()
        .flex_col()
        .overflow_hidden()
}

pub(super) fn setting_row(
    label: &str,
    description: &str,
    control: impl IntoElement,
    with_border: bool,
    theme: ThemeTokens,
) -> impl IntoElement {
    div()
        .w_full()
        .px(px(14.))
        .py(px(11.))
        .when(with_border, |el| {
            el.border_b_1().border_color(theme.border_hairline)
        })
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_1)
                        .child(label.to_string()),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.text_3)
                        .child(description.to_string()),
                ),
        )
        .child(div().flex_shrink_0().child(control))
}

pub(super) fn mono_pill(value: &str, theme: ThemeTokens) -> impl IntoElement {
    div()
        .px(px(8.))
        .py(px(3.))
        .rounded(px(CONTROL_RADIUS))
        .border_1()
        .border_color(theme.border_hairline)
        .bg(theme.surface_inset)
        .font_family(mono_font_family())
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.text_1)
        .child(value.to_string())
}

pub(super) fn status_pill(label: &str, positive: bool, theme: ThemeTokens) -> impl IntoElement {
    div()
        .px(px(8.))
        .py(px(3.))
        .rounded_full()
        .border_1()
        .border_color(if positive {
            theme.success_border
        } else {
            theme.warning_border
        })
        .bg(if positive {
            theme.success_soft
        } else {
            theme.warning_soft
        })
        .flex()
        .items_center()
        .gap(px(5.))
        .child(div().size(px(6.)).rounded_full().bg(if positive {
            theme.success
        } else {
            theme.warning_text
        }))
        .child(
            div()
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if positive {
                    theme.success
                } else {
                    theme.warning_text
                })
                .child(label.to_string()),
        )
}

pub(super) fn stacked_setting_row(
    label: &str,
    description: &str,
    control: impl IntoElement,
    with_border: bool,
    theme: ThemeTokens,
) -> impl IntoElement {
    div()
        .w_full()
        .px(px(14.))
        .py(px(11.))
        .when(with_border, |el| {
            el.border_b_1().border_color(theme.border_hairline)
        })
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_1)
                        .child(label.to_string()),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.text_3)
                        .child(description.to_string()),
                ),
        )
        .child(control)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BtnStyle {
    Primary,
    Secondary,
    Danger,
}

pub(super) fn action_btn(
    label: impl Into<String>,
    icon_name: Option<&'static str>,
    style: BtnStyle,
    theme: ThemeTokens,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let text = label.into();
    let (bg, border, fg, hover_bg) = match style {
        BtnStyle::Primary => (
            theme.accent_fill,
            theme.accent_fill,
            theme.on_accent_fill,
            theme.accent_strong,
        ),
        BtnStyle::Secondary => (
            theme.surface_inset,
            theme.border_hairline,
            theme.text_1,
            theme.surface_hover,
        ),
        BtnStyle::Danger => (
            theme.danger_bg,
            theme.danger_border,
            theme.danger,
            theme.danger_bg,
        ),
    };

    div()
        .h(px(26.))
        .px(px(10.))
        .rounded(px(CONTROL_RADIUS))
        .border_1()
        .border_color(border)
        .bg(bg)
        .hover(move |s| s.bg(hover_bg))
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(5.))
        .flex_shrink_0()
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
            cx.stop_propagation();
            on_click(window, cx);
        })
        .when_some(icon_name, |el, name| el.child(icon(name, 12.0, fg)))
        .child(text)
}

pub(super) fn input_box(
    input: Entity<TextInputWindow>,
    focused: bool,
    width: Option<f32>,
    theme: ThemeTokens,
) -> impl IntoElement {
    let click_input = input.clone();
    let mut box_el = div()
        .h(px(30.))
        .px(px(9.))
        .rounded(px(CONTROL_RADIUS))
        .border_1()
        .border_color(if focused {
            theme.border_accent
        } else {
            theme.border_hairline
        })
        .bg(theme.surface_inset)
        .flex()
        .items_center()
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
            click_input.update(cx, |inp, cx| inp.focus_from_container(window, cx));
            cx.stop_propagation();
        })
        .child(input);

    if let Some(w) = width {
        box_el = box_el.w(px(w)).flex_shrink_0();
    } else {
        box_el = box_el.w_full().min_w_0();
    }
    box_el
}

pub(super) fn multiline_input_box(
    input: Entity<TextInputWindow>,
    focused: bool,
    theme: ThemeTokens,
) -> impl IntoElement {
    let click_input = input.clone();
    div()
        .w_full()
        .min_w_0()
        .px(px(10.))
        .py(px(8.))
        .rounded(px(CONTROL_RADIUS))
        .border_1()
        .border_color(if focused {
            theme.border_accent
        } else {
            theme.border_hairline
        })
        .bg(theme.surface_inset)
        .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
            click_input.update(cx, |inp, cx| inp.focus_from_container(window, cx));
            cx.stop_propagation();
        })
        .child(input)
}

pub(super) fn feedback_banner(
    feedback: Option<&(bool, String)>,
    theme: ThemeTokens,
) -> impl IntoElement {
    let Some((ok, message)) = feedback else {
        return div();
    };
    let (bg, border, fg, icon_name) = if *ok {
        (
            theme.success_soft,
            theme.success_border,
            theme.success,
            "check",
        )
    } else {
        (
            theme.danger_bg,
            theme.danger_border,
            theme.danger,
            "alert-circle",
        )
    };
    div()
        .w_full()
        .px(px(11.))
        .py(px(8.))
        .rounded(px(CONTROL_RADIUS))
        .border_1()
        .border_color(border)
        .bg(bg)
        .flex()
        .items_center()
        .gap(px(7.))
        .child(icon(icon_name, 13.0, fg))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(fg)
                .child(message.clone()),
        )
}

pub(super) fn segmented_track(theme: ThemeTokens) -> gpui::Div {
    div()
        .p(px(2.))
        .rounded(px(CONTROL_RADIUS))
        .bg(theme.surface_inset)
        .border_1()
        .border_color(theme.border_hairline)
        .flex()
        .items_center()
        .gap(px(2.))
}

pub(super) fn segmented_btn(
    label: impl Into<String>,
    active: bool,
    theme: ThemeTokens,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let text = label.into();
    let mut el = div()
        .h(px(24.))
        .px(px(9.))
        .rounded(px(4.))
        .cursor_pointer()
        .border_1()
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(11.5))
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(if active { theme.text_1 } else { theme.text_2 });

    if active {
        el = el
            .bg(theme.surface)
            .border_color(theme.border_hairline)
            .shadow(theme.shadow_xs());
    } else {
        el = el
            .border_color(transparent_black())
            .hover(|s| s.text_color(theme.text_1));
    }

    el.on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
        cx.stop_propagation();
        on_click(window, cx);
    })
    .child(text)
}
