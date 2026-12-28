//! 设置窗口 OCR 识别页签（可切换引擎/精度/识别语言，管理 OpenAI 兼容多端点与 Prompt；绝不渲染明文 API Key）。

use gpui::{
    div, prelude::*, px, App, Context, Entity, FocusHandle, FontWeight, IntoElement, MouseButton,
    Window,
};
use ipaste_core::model::{AppSettings, Language, OcrEngine, OcrMode};
use ipaste_ocr::installer::source::OcrModelStatus;

use crate::assets::icon;
use crate::i18n::PrimaryUiStrings;
use crate::text_input::TextInputWindow;
use crate::theme::{mono_font_family, ThemeTokens, CONTROL_RADIUS};
use crate::views::ocr::result_panel::activatable;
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
    InstallModels,
    ReinstallModels,
    CancelModelInstall,
    RetryModelStatus,
    RemoveModels,
}

/// 本地识别模型卡片的状态机。`Unknown` 是初始态（尚未查询安装状态）。
#[derive(Debug, Clone, PartialEq)]
pub enum ModelInstallState {
    Unknown,
    Loading,
    CheckFailed(String),
    Ready(OcrModelStatus),
    Installing { downloaded: u64, total: u64 },
    Failed(String),
    Cancelling,
    ConfirmRemove,
    Removing,
}

/// 模型卡片状态机事件：进入分区 / 状态加载完成 / 安装进度 / 安装结果 / 删除请求。
#[derive(Debug, Clone, PartialEq)]
pub enum ModelInstallEvent {
    SectionEntered,
    StatusLoaded(OcrModelStatus),
    Progress(u64, u64),
    Succeeded,
    Failed(String),
    InstallRequested,
    ReinstallRequested,
    CancelRequested,
    RemoveRequested,
    Removed,
}

/// reducer 产生的副作用，由窗口层运行：拉取状态 / 开始安装 / 开始删除。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelInstallEffect {
    LoadStatus,
    StartInstall,
    CancelInstall,
    StartRemove,
}

/// 本地模型下载/删除卡片的纯 reducer（窗口层据效果派发动作）。
pub fn reduce_model_install(
    state: &mut ModelInstallState,
    event: ModelInstallEvent,
) -> Option<ModelInstallEffect> {
    use ModelInstallEffect as Effect;
    use ModelInstallEvent as Event;
    use ModelInstallState as State;

    match (&*state, event) {
        (State::Unknown | State::CheckFailed(_), Event::SectionEntered) => Some(Effect::LoadStatus),
        (State::Loading, Event::StatusLoaded(status)) => {
            *state = State::Ready(status);
            None
        }
        (State::Loading, Event::Failed(msg)) => {
            *state = State::CheckFailed(msg);
            None
        }
        (State::Installing { .. }, Event::Progress(downloaded, total)) => {
            *state = State::Installing { downloaded, total };
            None
        }
        (State::Installing { .. }, Event::CancelRequested) => {
            *state = State::Cancelling;
            Some(Effect::CancelInstall)
        }
        (State::Installing { .. }, Event::Succeeded)
        | (State::Cancelling, Event::Succeeded | Event::Failed(_))
        | (State::Removing, Event::Removed) => {
            *state = State::Unknown;
            Some(Effect::LoadStatus)
        }
        (State::Installing { .. }, Event::Failed(msg)) => {
            *state = State::Failed(msg);
            None
        }
        (
            State::Ready(OcrModelStatus {
                installed: false, ..
            })
            | State::Failed(_),
            Event::InstallRequested,
        )
        | (
            State::Ready(OcrModelStatus {
                installed: true, ..
            }),
            Event::ReinstallRequested,
        ) => {
            *state = State::Installing {
                downloaded: 0,
                total: 0,
            };
            Some(Effect::StartInstall)
        }
        (State::Ready(status), Event::RemoveRequested) if status.installed => {
            *state = State::ConfirmRemove;
            None
        }
        (State::ConfirmRemove, Event::RemoveRequested) => {
            *state = State::Removing;
            Some(Effect::StartRemove)
        }
        _ => None,
    }
}

pub struct OcrPromptRowView {
    pub role: String,
    pub input: Entity<TextInputWindow>,
}

/// 本地模型卡片上两个可聚焦控件的焦点句柄：下载、删除。
/// 删除是破坏性操作，需要二次确认（先确认，再真正删除）。
#[derive(Clone)]
pub struct ModelInstallFocusHandles {
    pub download: FocusHandle,
    pub delete: FocusHandle,
}

impl ModelInstallFocusHandles {
    pub fn new(cx: &mut Context<crate::windows::settings::SettingsWindow>) -> Self {
        Self {
            download: cx.focus_handle(),
            delete: cx.focus_handle(),
        }
    }
}

pub struct OcrFormView<'a> {
    pub ocr_language: &'a str,
    pub selected_profile_id: Option<&'a str>,
    pub saving_profile: bool,
    pub name_input: Entity<TextInputWindow>,
    pub base_url_input: Entity<TextInputWindow>,
    pub model_input: Entity<TextInputWindow>,
    pub api_key_input: Entity<TextInputWindow>,
    pub prompt_rows: &'a [OcrPromptRowView],
    pub focused_field: Option<OcrField>,
    pub feedback: Option<&'a (bool, String)>,
    /// 本地识别模型卡片状态（进入分区时由窗口层刷新）。
    pub model_install: &'a ModelInstallState,
    /// 模型卡片控件焦点句柄与当前聚焦句柄（用于可见焦点环）。
    pub model_focus: &'a ModelInstallFocusHandles,
    pub focused_handle: Option<FocusHandle>,
}

/// 「本地识别模型」卡片：展示安装状态、提供下载/重新下载与二次确认删除，并显示安装字节进度。
/// 两个控件都是 Tab 停靠点（`tab_stop(true)`），聚焦时显示可见焦点环；删除需再点一次确认。
fn render_model_install_card(
    mode: OcrMode,
    state: &ModelInstallState,
    focus: &ModelInstallFocusHandles,
    focused_handle: Option<FocusHandle>,
    zh: bool,
    theme: ThemeTokens,
    on_action: impl Fn(OcrAction, &mut Window, &mut App) + Clone + 'static,
) -> gpui::Div {
    let download_tab = 0;
    let delete_tab = 1;
    let download_focused = focused_handle.as_ref() == Some(&focus.download);
    let delete_focused = focused_handle.as_ref() == Some(&focus.delete);

    // 头部徽章：简短状态词。详情行承载完整文案（错误原文 / 字节进度），避免徽章里塞长文本。
    let (pill_text, pill_positive, detail, detail_color) = match state {
        ModelInstallState::Unknown | ModelInstallState::Loading => (
            if zh { "检测中…" } else { "Checking…" }.to_string(),
            false,
            None,
            theme.text_2,
        ),
        ModelInstallState::Ready(status) => {
            if status.installed {
                let version = status
                    .engine_version
                    .as_deref()
                    .filter(|v| !v.is_empty())
                    .unwrap_or("0");
                (
                    if zh { "已安装" } else { "Installed" }.to_string(),
                    true,
                    Some(format!("v{version}")),
                    theme.text_2,
                )
            } else if status.missing_files.is_empty() {
                (
                    if zh { "未安装" } else { "Not installed" }.to_string(),
                    false,
                    None,
                    theme.text_2,
                )
            } else {
                (
                    if zh { "文件缺失" } else { "Incomplete" }.to_string(),
                    false,
                    Some(if zh {
                        format!("缺失 {} 个文件", status.missing_files.len())
                    } else {
                        format!("{} file(s) missing", status.missing_files.len())
                    }),
                    theme.warning_text,
                )
            }
        }
        ModelInstallState::Installing { downloaded, total } => {
            let detail = if *total > 0 {
                let percent = (downloaded.saturating_mul(100) / total).min(100);
                if zh {
                    format!("当前文件 {downloaded} / {total} 字节（{percent}%）")
                } else {
                    format!("Current file {downloaded} / {total} bytes ({percent}%)")
                }
            } else if zh {
                "正在连接下载源…".to_string()
            } else {
                "Connecting…".to_string()
            };
            (
                if zh { "下载中" } else { "Downloading" }.to_string(),
                false,
                Some(detail),
                theme.accent_strong,
            )
        }
        ModelInstallState::Cancelling | ModelInstallState::Removing => (
            match (state, zh) {
                (ModelInstallState::Cancelling, true) => "正在取消…",
                (ModelInstallState::Cancelling, false) => "Cancelling…",
                (_, true) => "正在删除…",
                (_, false) => "Removing…",
            }
            .to_string(),
            false,
            None,
            theme.text_2,
        ),
        ModelInstallState::Failed(msg) | ModelInstallState::CheckFailed(msg) => (
            if zh { "失败" } else { "Failed" }.to_string(),
            false,
            Some(msg.clone()),
            theme.danger,
        ),
        ModelInstallState::ConfirmRemove => (
            if zh { "待确认" } else { "Confirm" }.to_string(),
            false,
            Some(
                if zh {
                    "确认删除本地模型？此操作不可撤销"
                } else {
                    "Delete local models? This cannot be undone."
                }
                .to_string(),
            ),
            theme.danger,
        ),
    };

    let on_download = on_action.clone();
    let on_delete = on_action.clone();

    // 绑定渲染时的意图，延迟的下载事件不能反过来取消刚开始的任务。
    let (install_label, install_action) = match state {
        ModelInstallState::Ready(s) if s.installed => (
            if zh { "重新下载" } else { "Re-download" },
            Some(OcrAction::ReinstallModels),
        ),
        ModelInstallState::Ready(_) => (
            if zh { "下载" } else { "Download" },
            Some(OcrAction::InstallModels),
        ),
        ModelInstallState::Failed(_) => (
            if zh { "重试" } else { "Retry" },
            Some(OcrAction::InstallModels),
        ),
        ModelInstallState::CheckFailed(_) => (
            if zh { "重新检测" } else { "Check again" },
            Some(OcrAction::RetryModelStatus),
        ),
        ModelInstallState::Installing { .. } => (
            if zh { "取消下载" } else { "Cancel" },
            Some(OcrAction::CancelModelInstall),
        ),
        _ => (if zh { "下载" } else { "Download" }, None),
    };
    let install_enabled = install_action.is_some();
    let install_key_action = install_action.clone();
    let download_btn = {
        let on_download = on_download.clone();
        let on_key_download = on_download.clone();
        activatable(
            div()
                .debug_selector(|| "ocr-model-install-download".into())
                .h(px(28.))
                .px(px(12.))
                .rounded(px(CONTROL_RADIUS))
                .when(install_enabled, |el| el.cursor_pointer())
                .border_1()
                .bg(if install_enabled {
                    theme.accent_fill
                } else {
                    theme.surface_inset
                })
                .hover(move |s| {
                    if install_enabled {
                        s.bg(theme.accent_strong)
                    } else {
                        s
                    }
                })
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if install_enabled {
                    theme.on_accent_fill
                } else {
                    theme.text_3
                })
                .flex()
                .items_center()
                .gap(px(5.))
                .child(icon(
                    "download",
                    12.5,
                    if install_enabled {
                        theme.on_accent_fill
                    } else {
                        theme.text_3
                    },
                ))
                .child(install_label),
            focus.download.clone(),
            download_tab,
            download_focused,
            install_enabled,
            false,
            theme,
            move |w, cx| {
                if let Some(action) = install_key_action.clone() {
                    on_key_download(action, w, cx);
                }
            },
            move |w, cx| {
                if let Some(action) = install_action.clone() {
                    on_download(action, w, cx);
                }
            },
        )
    };

    // 删除：破坏性操作（危险色描边），需二次确认；仅已安装时可点。
    let delete_enabled = matches!(state, ModelInstallState::Ready(s) if s.installed);
    let confirming = matches!(state, ModelInstallState::ConfirmRemove);
    // 闭包需 'static：把对 state 的判断固化成 bool，不在闭包里借用 state。
    let delete_active = delete_enabled || confirming;
    let delete_label = match state {
        ModelInstallState::ConfirmRemove => {
            if zh {
                "确认删除？"
            } else {
                "Confirm?"
            }
        }
        _ => {
            if zh {
                "删除"
            } else {
                "Delete"
            }
        }
    };
    let delete_btn = {
        let on_delete = on_delete.clone();
        let on_key_delete = on_delete.clone();
        activatable(
            div()
                .debug_selector(|| "ocr-model-install-delete".into())
                .h(px(28.))
                .px(px(12.))
                .rounded(px(CONTROL_RADIUS))
                .when(delete_active, |el| el.cursor_pointer())
                .border_1()
                .border_color(if delete_active {
                    theme.danger_border
                } else {
                    theme.border_hairline
                })
                .bg(if delete_active {
                    theme.danger_bg
                } else {
                    theme.surface_inset
                })
                .hover(move |s| {
                    if delete_active {
                        s.bg(theme.danger_bg)
                    } else {
                        s
                    }
                })
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if delete_active {
                    theme.danger
                } else {
                    theme.text_3
                })
                .flex()
                .items_center()
                .gap(px(5.))
                .child(icon(
                    "trash",
                    12.5,
                    if delete_active {
                        theme.danger
                    } else {
                        theme.text_3
                    },
                ))
                .child(delete_label),
            focus.delete.clone(),
            delete_tab,
            delete_focused,
            false,
            false,
            theme,
            move |w, cx| {
                if delete_active {
                    on_key_delete(OcrAction::RemoveModels, w, cx);
                }
            },
            move |w, cx| {
                if delete_active {
                    on_delete(OcrAction::RemoveModels, w, cx);
                }
            },
        )
    };

    settings_card(theme).child(
        div()
            .debug_selector(|| "ocr-model-install".into())
            .w_full()
            .px(px(14.))
            .py(px(12.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_1)
                            .child(match (mode, zh) {
                                (OcrMode::Fast, true) => "本地识别模型 · 快速",
                                (OcrMode::Best, true) => "本地识别模型 · 精确",
                                (OcrMode::Fast, false) => "Local Models · Fast",
                                (OcrMode::Best, false) => "Local Models · Best",
                            }),
                    )
                    .child(status_pill(&pill_text, pill_positive, theme)),
            )
            .when(
                matches!(state, ModelInstallState::Installing { .. }),
                |el| {
                    el.child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_2)
                            .child(if zh {
                                "切换识别精度或关闭设置窗口会取消本次下载。"
                            } else {
                                "Switching precision or closing Settings cancels this download."
                            }),
                    )
                },
            )
            .when_some(detail, |el, detail| {
                el.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(detail_color)
                        .child(detail),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.))
                    .child(download_btn)
                    .child(delete_btn),
            ),
    )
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
                        match (zh, form.saving_profile) {
                            (true, true) => "正在保存…",
                            (false, true) => "Saving…",
                            (true, false) => "保存配置",
                            (false, false) => "Save Profile",
                        },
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
        .child(render_model_install_card(
            settings.ocr_mode,
            form.model_install,
            form.model_focus,
            form.focused_handle.clone(),
            zh,
            theme,
            on_action.clone(),
        ))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn status(installed: bool) -> OcrModelStatus {
        OcrModelStatus {
            mode: OcrMode::Fast,
            installed,
            engine_version: if installed {
                Some("2.1.0".into())
            } else {
                None
            },
            downloaded_bytes: if installed { 100 } else { 0 },
            total_bytes: if installed { 100 } else { 0 },
            missing_files: Vec::new(),
        }
    }

    #[test]
    fn section_entered_loads_status() {
        let mut state = ModelInstallState::Unknown;
        let effect = reduce_model_install(&mut state, ModelInstallEvent::SectionEntered);
        assert_eq!(effect, Some(ModelInstallEffect::LoadStatus));
        assert_eq!(state, ModelInstallState::Unknown);
        // 非 Unknown 状态下重复进入分区不再加载
        let mut ready = ModelInstallState::Ready(status(true));
        assert_eq!(
            reduce_model_install(&mut ready, ModelInstallEvent::SectionEntered),
            None
        );
    }

    #[test]
    fn install_requested_starts_only_from_ready_or_failed() {
        // Unknown / Installing：忽略
        let mut unknown = ModelInstallState::Unknown;
        assert_eq!(
            reduce_model_install(&mut unknown, ModelInstallEvent::InstallRequested),
            None
        );
        let mut installing = ModelInstallState::Installing {
            downloaded: 0,
            total: 10,
        };
        assert_eq!(
            reduce_model_install(&mut installing, ModelInstallEvent::InstallRequested),
            None
        );
        // Ready{installed:false}：开始安装
        let mut ready = ModelInstallState::Ready(status(false));
        assert_eq!(
            reduce_model_install(&mut ready, ModelInstallEvent::InstallRequested),
            Some(ModelInstallEffect::StartInstall)
        );
        assert!(matches!(
            ready,
            ModelInstallState::Installing {
                downloaded: 0,
                total: 0
            }
        ));
        // Failed：重试
        let mut failed = ModelInstallState::Failed("boom".into());
        assert_eq!(
            reduce_model_install(&mut failed, ModelInstallEvent::InstallRequested),
            Some(ModelInstallEffect::StartInstall)
        );
        assert!(matches!(
            failed,
            ModelInstallState::Installing {
                downloaded: 0,
                total: 0
            }
        ));
    }

    #[test]
    fn install_requested_is_ignored_when_already_installed() {
        let mut state = ModelInstallState::Ready(status(true));
        assert_eq!(
            reduce_model_install(&mut state, ModelInstallEvent::InstallRequested),
            None
        );
        assert_eq!(state, ModelInstallState::Ready(status(true)));
    }

    #[test]
    fn progress_updates_counters_and_success_reloads_status() {
        let mut state = ModelInstallState::Installing {
            downloaded: 0,
            total: 0,
        };
        assert_eq!(
            reduce_model_install(&mut state, ModelInstallEvent::Progress(5, 10)),
            None
        );
        assert_eq!(
            state,
            ModelInstallState::Installing {
                downloaded: 5,
                total: 10
            }
        );
        assert_eq!(
            reduce_model_install(&mut state, ModelInstallEvent::Succeeded),
            Some(ModelInstallEffect::LoadStatus)
        );
        // 下载结束后重新检查本地文件，旧进度不能覆盖检测状态
        assert_eq!(state, ModelInstallState::Unknown);
    }

    #[test]
    fn failed_keeps_error_text() {
        let mut state = ModelInstallState::Failed("boom".into());
        assert_eq!(
            reduce_model_install(&mut state, ModelInstallEvent::SectionEntered),
            None
        );
        assert_eq!(state, ModelInstallState::Failed("boom".into()));
        // Failed 只在 Installing 时更新；其它状态下的 Failed 不改状态
        let mut ready = ModelInstallState::Ready(status(false));
        assert_eq!(
            reduce_model_install(&mut ready, ModelInstallEvent::Failed("nope".into())),
            None
        );
        assert_eq!(ready, ModelInstallState::Ready(status(false)));
    }

    #[test]
    fn reinstall_is_explicit_and_cancel_waits_for_worker() {
        use ModelInstallEvent as Event;
        use ModelInstallState as State;
        let mut state = State::Ready(status(true));
        assert_eq!(
            reduce_model_install(&mut state, Event::ReinstallRequested),
            Some(ModelInstallEffect::StartInstall)
        );
        assert_eq!(
            reduce_model_install(&mut state, Event::CancelRequested),
            Some(ModelInstallEffect::CancelInstall)
        );
        for event in [
            Event::InstallRequested,
            Event::CancelRequested,
            Event::Progress(50, 100),
            Event::StatusLoaded(status(false)),
        ] {
            assert_eq!(reduce_model_install(&mut state, event), None);
            assert_eq!(state, State::Cancelling);
        }
        assert_eq!(
            reduce_model_install(&mut state, Event::Failed("cancelled".into())),
            Some(ModelInstallEffect::LoadStatus)
        );
        assert_eq!(state, State::Unknown);
    }

    #[test]
    fn status_retry_cannot_start_download_or_remove_an_uninstalled_model() {
        use ModelInstallEvent as Event;
        let mut state = ModelInstallState::Loading;
        reduce_model_install(&mut state, Event::Failed("read failed".into()));
        assert_eq!(
            reduce_model_install(&mut state, Event::InstallRequested),
            None
        );
        assert_eq!(
            reduce_model_install(&mut state, Event::SectionEntered),
            Some(ModelInstallEffect::LoadStatus)
        );
        state = ModelInstallState::Ready(status(false));
        assert_eq!(
            reduce_model_install(&mut state, Event::RemoveRequested),
            None
        );
        assert_eq!(state, ModelInstallState::Ready(status(false)));
    }

    #[test]
    fn remove_requires_confirmation() {
        // 第一次请求：进入确认，无副作用
        let mut state = ModelInstallState::Ready(status(true));
        assert_eq!(
            reduce_model_install(&mut state, ModelInstallEvent::RemoveRequested),
            None
        );
        assert_eq!(state, ModelInstallState::ConfirmRemove);
        // 第二次请求：真正删除
        assert_eq!(
            reduce_model_install(&mut state, ModelInstallEvent::RemoveRequested),
            Some(ModelInstallEffect::StartRemove)
        );
        assert_eq!(state, ModelInstallState::Removing);
        assert_eq!(
            reduce_model_install(&mut state, ModelInstallEvent::RemoveRequested),
            None
        );
        // 删除完成：回到 Unknown 并重新加载状态
        assert_eq!(
            reduce_model_install(&mut state, ModelInstallEvent::Removed),
            Some(ModelInstallEffect::LoadStatus)
        );
        assert_eq!(state, ModelInstallState::Unknown);
        // 非 Ready / ConfirmRemove 状态忽略删除请求
        let mut installing = ModelInstallState::Installing {
            downloaded: 0,
            total: 0,
        };
        assert_eq!(
            reduce_model_install(&mut installing, ModelInstallEvent::RemoveRequested),
            None
        );
    }
}
