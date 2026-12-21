//! 设置窗口 OCR 识别页签（可切换引擎/精度/识别语言，管理 OpenAI 兼容多端点与 Prompt；绝不渲染明文 API Key）。

use gpui::{div, prelude::*, px, App, Entity, FontWeight, IntoElement, MouseButton, Window};
use ipaste_core::model::{AppSettings, Language, OcrEngine, OcrMode};

use crate::i18n::PrimaryUiStrings;
use crate::text_input::TextInputWindow;
use crate::theme::{mono_font_family, ThemeTokens, CONTROL_RADIUS};
use crate::views::settings::general::{
    action_btn, feedback_banner, input_box, multiline_input_box, section_header, segmented_btn,
    segmented_track, settings_card, stacked_setting_row, status_pill, BtnStyle,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OcrField {
    Name,
    BaseUrl,
    Model,
    ApiKey,
    Prompt(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OcrAction {
    SetEngine(OcrEngine),
    SetMode(OcrMode),
    SetLanguage(String),
    StartNewProfile,
    SelectProfile(String),
    SetActiveProfile(String),
    DeleteProfile(String),
    SaveProfile,
    SetPromptRole { index: usize, role: String },
    AddPrompt,
    RemovePrompt(usize),
    SavePrompts,
    ResetPrompts,
    ClearAllProfiles,
}

pub struct OcrPromptRowView {
    pub role: String,
    pub input: Entity<TextInputWindow>,
}

pub struct OcrFormView<'a> {
    pub ocr_language: &'a str,
    pub selected_profile_id: Option<&'a str>,
    pub name_input: Entity<TextInputWindow>,
    pub base_url_input: Entity<TextInputWindow>,
    pub model_input: Entity<TextInputWindow>,
    pub api_key_input: Entity<TextInputWindow>,
    pub prompt_rows: &'a [OcrPromptRowView],
    pub focused_field: Option<OcrField>,
    pub feedback: Option<&'a (bool, String)>,
}

pub fn render_ocr_section(
    settings: &AppSettings,
    form: OcrFormView<'_>,
    strings: PrimaryUiStrings,
    theme: ThemeTokens,
    on_action: impl Fn(OcrAction, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let zh = matches!(settings.language, Language::System | Language::ZhCn);

    let on_eng_local = on_action.clone();
    let on_eng_manga = on_action.clone();
    let on_eng_openai = on_action.clone();
    let engine_ctrl = segmented_track(theme)
        .child(segmented_btn(
            if zh { "本地引擎" } else { "Local" },
            settings.ocr_engine == OcrEngine::Local,
            theme,
            move |w, cx| on_eng_local(OcrAction::SetEngine(OcrEngine::Local), w, cx),
        ))
        .child(segmented_btn(
            "Manga-OCR",
            settings.ocr_engine == OcrEngine::Manga,
            theme,
            move |w, cx| on_eng_manga(OcrAction::SetEngine(OcrEngine::Manga), w, cx),
        ))
        .child(segmented_btn(
            if zh { "OpenAI 兼容" } else { "OpenAI" },
            settings.ocr_engine == OcrEngine::Openai,
            theme,
            move |w, cx| on_eng_openai(OcrAction::SetEngine(OcrEngine::Openai), w, cx),
        ));

    let on_mode_fast = on_action.clone();
    let on_mode_best = on_action.clone();
    let mode_ctrl = segmented_track(theme)
        .child(segmented_btn(
            if zh { "快速模式" } else { "Fast" },
            settings.ocr_mode == OcrMode::Fast,
            theme,
            move |w, cx| on_mode_fast(OcrAction::SetMode(OcrMode::Fast), w, cx),
        ))
        .child(segmented_btn(
            if zh { "精确模式" } else { "Best" },
            settings.ocr_mode == OcrMode::Best,
            theme,
            move |w, cx| on_mode_best(OcrAction::SetMode(OcrMode::Best), w, cx),
        ));

    let lang_options: [(&str, &str); 5] = [
        ("auto", if zh { "自动" } else { "Auto" }),
        ("zh-CN", "中文"),
        ("en", "EN"),
        ("ja", "日本語"),
        ("ko", "한국어"),
    ];
    let mut lang_ctrl = segmented_track(theme);
    for (code, label) in lang_options {
        let cb = on_action.clone();
        let code_owned = code.to_string();
        lang_ctrl = lang_ctrl.child(segmented_btn(
            label,
            form.ocr_language == code,
            theme,
            move |w, cx| cb(OcrAction::SetLanguage(code_owned.clone()), w, cx),
        ));
    }

    let on_new = on_action.clone();
    let on_clear = on_action.clone();
    let on_save = on_action.clone();
    let on_add_prompt = on_action.clone();
    let on_reset_prompts = on_action.clone();
    let on_save_prompts = on_action.clone();

    let profiles = &settings.cloud_ocr.openai_profiles;
    let active_id = settings.cloud_ocr.active_openai_profile_id.as_str();

    let mut cloud_card = settings_card(theme).child(
        div()
            .w_full()
            .px(px(14.))
            .py(px(11.))
            .border_b_1()
            .border_color(theme.border_hairline)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_1)
                            .child(if zh {
                                "OpenAI 兼容接口"
                            } else {
                                "OpenAI-Compatible Endpoints"
                            }),
                    )
                    .child(status_pill(
                        if settings.cloud_ocr.configured {
                            if zh {
                                "已配置"
                            } else {
                                "Configured"
                            }
                        } else if zh {
                            "未配置"
                        } else {
                            "Local Only"
                        },
                        settings.cloud_ocr.configured,
                        theme,
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(action_btn(
                        if zh { "+ 新增端点" } else { "+ New" },
                        None,
                        BtnStyle::Secondary,
                        theme,
                        move |w, cx| on_new(OcrAction::StartNewProfile, w, cx),
                    ))
                    .when(!profiles.is_empty(), |el| {
                        let cb = on_clear.clone();
                        el.child(action_btn(
                            if zh { "清空全部" } else { "Clear All" },
                            Some("trash"),
                            BtnStyle::Danger,
                            theme,
                            move |w, cx| cb(OcrAction::ClearAllProfiles, w, cx),
                        ))
                    }),
            ),
    );

    if !profiles.is_empty() {
        let mut list = div()
            .w_full()
            .px(px(14.))
            .py(px(10.))
            .border_b_1()
            .border_color(theme.border_hairline)
            .flex()
            .flex_col()
            .gap(px(6.));

        for p in profiles {
            let pid_sel = p.id.clone();
            let pid_act = p.id.clone();
            let pid_del = p.id.clone();
            let cb_sel = on_action.clone();
            let cb_act = on_action.clone();
            let cb_del = on_action.clone();
            let is_selected = form.selected_profile_id == Some(p.id.as_str());
            let is_active = p.id == active_id;
            let title = if p.name.trim().is_empty() {
                p.model.clone()
            } else {
                p.name.clone()
            };

            list = list.child(
                div()
                    .w_full()
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(CONTROL_RADIUS))
                    .border_1()
                    .border_color(if is_selected {
                        theme.border_accent
                    } else {
                        theme.border_hairline
                    })
                    .bg(if is_selected {
                        theme.row_selected
                    } else {
                        theme.surface_inset
                    })
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .on_mouse_down(MouseButton::Left, move |_ev, window, cx| {
                        cx.stop_propagation();
                        cb_sel(OcrAction::SelectProfile(pid_sel.clone()), window, cx);
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .truncate()
                                            .text_size(px(12.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_1)
                                            .child(title),
                                    )
                                    .when(is_active, |el| {
                                        el.child(
                                            div()
                                                .px(px(5.))
                                                .py(px(1.))
                                                .rounded(px(4.))
                                                .bg(theme.accent_soft)
                                                .text_size(px(10.))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.accent_strong)
                                                .child(if zh { "主接口" } else { "Primary" }),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .truncate()
                                    .font_family(mono_font_family())
                                    .text_size(px(10.5))
                                    .text_color(theme.text_3)
                                    .child(format!("{} · {}", p.model, p.base_url)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .flex_shrink_0()
                            .when(!is_active, |el| {
                                el.child(action_btn(
                                    if zh { "设为主接口" } else { "Set Primary" },
                                    None,
                                    BtnStyle::Secondary,
                                    theme,
                                    move |w, cx| {
                                        cb_act(OcrAction::SetActiveProfile(pid_act.clone()), w, cx)
                                    },
                                ))
                            })
                            .child(action_btn(
                                if zh { "删除" } else { "Delete" },
                                Some("trash"),
                                BtnStyle::Danger,
                                theme,
                                move |w, cx| {
                                    cb_del(OcrAction::DeleteProfile(pid_del.clone()), w, cx)
                                },
                            )),
                    ),
            );
        }
        cloud_card = cloud_card.child(list);
    }

    let editing_banner = if form.selected_profile_id.is_some() {
        if zh {
            "编辑已选端点（修改后点击「保存配置」生效）"
        } else {
            "Editing selected endpoint (click Save Profile to persist)"
        }
    } else if zh {
        "新增 OpenAI 兼容端点（API Key 仅安全存于系统凭据库，本地端点可留空）"
    } else {
        "Add OpenAI-compatible endpoint (API keys are stored only in OS keyring)"
    };

    cloud_card = cloud_card.child(
        div()
            .w_full()
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_2)
                    .child(editing_banner),
            )
            .child(labeled_field(
                if zh {
                    "配置名称（选填）"
                } else {
                    "Profile Name (Optional)"
                },
                input_box(
                    form.name_input,
                    form.focused_field == Some(OcrField::Name),
                    None,
                    theme,
                ),
                theme,
            ))
            .child(labeled_field(
                "Base URL",
                input_box(
                    form.base_url_input,
                    form.focused_field == Some(OcrField::BaseUrl),
                    None,
                    theme,
                ),
                theme,
            ))
            .child(labeled_field(
                if zh { "模型名称" } else { "Model" },
                input_box(
                    form.model_input,
                    form.focused_field == Some(OcrField::Model),
                    None,
                    theme,
                ),
                theme,
            ))
            .child(labeled_field(
                if zh {
                    "API Key（保持 •••••••• 不变；清空并保存将移除密钥，本地端点可留空）"
                } else {
                    "API Key (keep •••••••• unchanged; clear & save to remove; optional for local)"
                },
                input_box(
                    form.api_key_input,
                    form.focused_field == Some(OcrField::ApiKey),
                    None,
                    theme,
                ),
                theme,
            ))
            .child(
                div()
                    .pt(px(2.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(action_btn(
                        if zh { "保存配置" } else { "Save Profile" },
                        Some("save"),
                        BtnStyle::Primary,
                        theme,
                        move |w, cx| on_save(OcrAction::SaveProfile, w, cx),
                    )),
            ),
    );

    let prompt_count = form.prompt_rows.len();
    let mut prompts_body = div()
        .w_full()
        .p(px(14.))
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(
            div()
                .w_full()
                .px(px(10.))
                .py(px(7.))
                .rounded(px(CONTROL_RADIUS))
                .border_1()
                .border_color(theme.border_hairline)
                .bg(theme.surface_inset)
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.))
                .text_size(px(11.))
                .text_color(theme.text_2)
                .child(if zh {
                    "支持占位符："
                } else {
                    "Placeholder:"
                })
                .child(
                    div()
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(theme.accent_soft)
                        .font_family(mono_font_family())
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.accent_strong)
                        .child("{recognition_language}"),
                )
                .child(if zh {
                    "（发送时自动替换为上方识别语言偏好；按 Enter 可换行，支持多行自动折行）"
                } else {
                    "(auto-replaced with the recognition language above; Enter inserts a newline)"
                }),
        );

    for (idx, row) in form.prompt_rows.iter().enumerate() {
        let is_system = row.role.eq_ignore_ascii_case("system");
        let cb_sys = on_action.clone();
        let cb_usr = on_action.clone();
        let cb_rm = on_action.clone();
        let focused = form.focused_field == Some(OcrField::Prompt(idx));

        let role_ctrl = segmented_track(theme)
            .child(segmented_btn("System", is_system, theme, move |w, cx| {
                cb_sys(
                    OcrAction::SetPromptRole {
                        index: idx,
                        role: "system".to_string(),
                    },
                    w,
                    cx,
                );
            }))
            .child(segmented_btn("User", !is_system, theme, move |w, cx| {
                cb_usr(
                    OcrAction::SetPromptRole {
                        index: idx,
                        role: "user".to_string(),
                    },
                    w,
                    cx,
                );
            }));

        let prompt_item = div()
            .w_full()
            .p(px(10.))
            .rounded(px(CONTROL_RADIUS))
            .border_1()
            .border_color(theme.border_hairline)
            .bg(theme.surface)
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .font_family(mono_font_family())
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_3)
                                    .child(format!("#{}", idx + 1)),
                            )
                            .child(role_ctrl),
                    )
                    .when(prompt_count > 1, |el| {
                        el.child(action_btn(
                            if zh { "删除" } else { "Remove" },
                            Some("trash"),
                            BtnStyle::Danger,
                            theme,
                            move |w, cx| cb_rm(OcrAction::RemovePrompt(idx), w, cx),
                        ))
                    }),
            )
            .child(multiline_input_box(row.input.clone(), focused, theme));

        prompts_body = prompts_body.child(prompt_item);
    }

    let prompts_card = settings_card(theme)
        .child(
            div()
                .w_full()
                .px(px(14.))
                .py(px(11.))
                .border_b_1()
                .border_color(theme.border_hairline)
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_1)
                                .child(if zh {
                                    "识别提示词（所有端点共用）"
                                } else {
                                    "Recognition Prompts (Shared)"
                                }),
                        )
                        .child(
                            div()
                                .px(px(6.))
                                .py(px(2.))
                                .rounded_full()
                                .bg(theme.surface_inset)
                                .border_1()
                                .border_color(theme.border_hairline)
                                .font_family(mono_font_family())
                                .text_size(px(10.5))
                                .text_color(theme.text_2)
                                .child(if zh {
                                    format!("{prompt_count} 条")
                                } else {
                                    format!("{prompt_count} msgs")
                                }),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(action_btn(
                            if zh { "+ 添加" } else { "+ Add" },
                            None,
                            BtnStyle::Secondary,
                            theme,
                            move |w, cx| on_add_prompt(OcrAction::AddPrompt, w, cx),
                        ))
                        .child(action_btn(
                            if zh { "恢复默认" } else { "Reset" },
                            Some("refresh-cw"),
                            BtnStyle::Secondary,
                            theme,
                            move |w, cx| on_reset_prompts(OcrAction::ResetPrompts, w, cx),
                        ))
                        .child(action_btn(
                            if zh {
                                "保存提示词"
                            } else {
                                "Save Prompts"
                            },
                            Some("save"),
                            BtnStyle::Primary,
                            theme,
                            move |w, cx| on_save_prompts(OcrAction::SavePrompts, w, cx),
                        )),
                ),
        )
        .child(prompts_body);

    div()
        .flex()
        .flex_col()
        .gap(px(14.))
        .child(section_header(
            strings.settings_ocr,
            if zh {
                "手动切换识别引擎、本地精度与语言偏好，并管理 OpenAI 兼容多端点配置"
            } else {
                "Configure OCR engine, local precision, language, and OpenAI-compatible profiles"
            },
            theme,
        ))
        .child(
            settings_card(theme)
                .child(stacked_setting_row(
                    if zh {
                        "默认识别引擎"
                    } else {
                        "Default Engine"
                    },
                    if zh {
                        "截图与图片查看器默认调用的 OCR 管线"
                    } else {
                        "Primary engine used for screenshot and image OCR"
                    },
                    div().flex().items_center().child(engine_ctrl),
                    true,
                    theme,
                ))
                .child(stacked_setting_row(
                    if zh {
                        "本地识别精度"
                    } else {
                        "Local Precision"
                    },
                    if zh {
                        "快速模式响应更快，精确模式复杂排版准确率更高"
                    } else {
                        "Balance recognition speed vs accuracy on local engine"
                    },
                    div().flex().items_center().child(mode_ctrl),
                    true,
                    theme,
                ))
                .child(stacked_setting_row(
                    if zh {
                        "识别语言偏好"
                    } else {
                        "Recognition Language"
                    },
                    if zh {
                        "用于本地 OCR 语言提示及云端 {recognition_language} 占位符插值"
                    } else {
                        "Hint for local OCR and {recognition_language} cloud prompt substitution"
                    },
                    div().flex().items_center().child(lang_ctrl),
                    false,
                    theme,
                )),
        )
        .child(feedback_banner(form.feedback, theme))
        .child(cloud_card)
        .child(prompts_card)
}

fn labeled_field(label: &str, control: impl IntoElement, theme: ThemeTokens) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_2)
                .child(label.to_string()),
        )
        .child(control)
}
