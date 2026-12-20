//! 设置：通用分组（Hairline Ledger 分组项 + 可交互分段控件：主题 / 布局 / 语言 / 默认行为）。

use gpui::{
    div, prelude::*, px, transparent_black, App, FontWeight, IntoElement, MouseButton, Window,
};
use ipaste_core::model::{AppSettings, Language, PanelLayout, PanelOpenBehavior};

use crate::i18n::PrimaryUiStrings;
use crate::theme::{mono_font_family, ThemeMode, ThemeTokens, CARD_RADIUS, CONTROL_RADIUS};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeneralAction {
    SetThemeMode(ThemeMode),
    SetLayout(PanelLayout),
    SetLanguage(Language),
    SetOpenBehavior(PanelOpenBehavior),
}

pub fn render_general_section(
    settings: &AppSettings,
    theme_mode: ThemeMode,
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
    let on_beh_last = on_action;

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
                    false,
                    theme,
                )),
        )
}

pub(super) fn section_header(
    title: &'static str,
    subtitle: &'static str,
    theme: ThemeTokens,
) -> impl IntoElement {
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
                .child(title),
        )
        .child(
            div()
                .text_size(px(12.))
                .text_color(theme.text_3)
                .child(subtitle),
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

fn segmented_track(theme: ThemeTokens) -> gpui::Div {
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

fn segmented_btn(
    label: &'static str,
    active: bool,
    theme: ThemeTokens,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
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
    .child(label)
}
