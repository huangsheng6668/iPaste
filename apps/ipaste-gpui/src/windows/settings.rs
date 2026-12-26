//! GPUI 设置窗口壳（196px 图标侧栏 + 2px 青绿脊线 + 全页签实时交互与持久化；脱敏 `AppSettings`，绝不渲染明文凭据）。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{
    div, prelude::*, px, App, Context, Entity, FocusHandle, Focusable, FontWeight, IntoElement,
    KeyDownEvent, MouseButton, Render, Subscription, Window,
};
use ipaste_core::model::{
    default_openai_ocr_prompts, AppSettings, CloudOcrPromptMessage, CloudOcrSettings,
    CloudSettings, CoreSnapshot, Language, OcrEngine, OcrMode, OpenaiOcrProfile, PanelLayout,
    PanelOpenBehavior, SettingsPatch,
};
use ipaste_core::util::{
    clean_append_copy_timeout_minutes, clean_ocr_language_preference, clean_retention_days,
    clean_shortcut_portable, shortcuts_conflict, APPEND_COPY_TIMEOUT_MAX_MINUTES,
    APPEND_COPY_TIMEOUT_MIN_MINUTES, DEFAULT_APPEND_COPY_TIMEOUT_MINUTES, DEFAULT_OCR_SHORTCUT,
    DEFAULT_RETENTION_DAYS, DEFAULT_SHORTCUT, MASKED_SECRET_SENTINEL, RETENTION_MAX_DAYS,
    RETENTION_MIN_DAYS,
};
use ipaste_platform::permissions::{PermissionKind, PermissionSnapshot};
use ipaste_updater::service::UpdaterState;

use crate::app::open_update_dialog_window_with_hook;
use crate::assets::icon;
use crate::i18n::strings_for;
use crate::services::AppCommands;
use crate::text_input::{TextInputEvent, TextInputWindow};
use crate::theme::{mono_font_family, ui_font_family, ThemeMode, CONTROL_RADIUS, SPINE_WIDTH};
use crate::views::settings::about::render_about_section;
use crate::views::settings::cloud_sync::render_cloud_sync_section;
use crate::views::settings::data::{render_data_section, DataAction, DataFormView, StorageStats};
use crate::views::settings::general::{render_general_section, GeneralAction};
use crate::views::settings::ocr::{
    reduce_model_install, render_ocr_section, ModelInstallEffect, ModelInstallEvent,
    ModelInstallFocusHandles, ModelInstallState, OcrAction, OcrField, OcrFormView,
    OcrPromptRowView,
};
use crate::views::settings::permissions::{render_permissions_section, PermissionsAction};
use crate::views::settings::shortcuts::{
    format_recorded_keystroke, render_shortcuts_section, ShortcutTarget, ShortcutsAction,
    ShortcutsView,
};
use crate::windows::update_dialog::BeforeInstallHook;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsSection {
    #[default]
    General,
    Shortcuts,
    Data,
    Permissions,
    Ocr,
    CloudSync,
    About,
}

pub struct OcrPromptEntry {
    pub role: String,
    pub input: Entity<TextInputWindow>,
}

pub struct SettingsWindow {
    pub active_section: SettingsSection,
    pub settings: AppSettings,
    pub theme_mode: ThemeMode,
    pub accessibility_granted: bool,
    pub screen_recording_granted: bool,
    pub release_channel: String,
    pub updater_state: UpdaterState,
    pub panel_shortcut_draft: String,
    pub ocr_shortcut_draft: String,
    pub recording_target: Option<ShortcutTarget>,
    pub ocr_language: String,
    pub storage_stats: StorageStats,
    pub selected_ocr_profile_id: Option<String>,
    pub retention_input: Entity<TextInputWindow>,
    pub timeout_input: Entity<TextInputWindow>,
    pub ocr_name_input: Entity<TextInputWindow>,
    pub ocr_base_url_input: Entity<TextInputWindow>,
    pub ocr_model_input: Entity<TextInputWindow>,
    pub ocr_api_key_input: Entity<TextInputWindow>,
    pub ocr_prompt_rows: Vec<OcrPromptEntry>,
    pub shortcuts_feedback: Option<(bool, String)>,
    pub data_feedback: Option<(bool, String)>,
    pub permissions_feedback: Option<(bool, String)>,
    pub ocr_feedback: Option<(bool, String)>,
    pub bootstrap_loaded: bool,
    /// 本地识别模型卡片的安装状态机（进入 OCR 分区时刷新）。
    pub model_install_state: ModelInstallState,
    /// 最近一次加载的模型状态，用于取消删除确认时无需重查。
    model_status_cache: Option<ipaste_ocr::installer::source::OcrModelStatus>,
    /// 模型卡片控件焦点句柄。
    model_focus: ModelInstallFocusHandles,
    user_modified_settings: bool,
    data_feedback_seq: u64,
    ocr_feedback_seq: u64,
    shortcuts_feedback_seq: u64,
    focus_handle: FocusHandle,
    commands: Option<AppCommands>,
    before_install_hook: Option<BeforeInstallHook>,
    _subscriptions: Vec<Subscription>,
}

impl Drop for SettingsWindow {
    fn drop(&mut self) {
        if self.recording_target.take().is_some() {
            if let Some(ref cmds) = self.commands {
                std::mem::drop(cmds.set_hotkeys_enabled(true));
            }
        }
    }
}

impl SettingsWindow {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        let settings = default_masked_settings();

        let retention_input = cx.new(|cx| {
            let mut input = TextInputWindow::new_embedded(window, cx);
            input.set_placeholder("30");
            input.set_text(&settings.retention_days.to_string(), cx);
            input
        });
        let timeout_input = cx.new(|cx| {
            let mut input = TextInputWindow::new_embedded(window, cx);
            input.set_placeholder("10");
            input.set_text(&settings.append_copy_timeout_minutes.to_string(), cx);
            input
        });
        let ocr_name_input = cx.new(|cx| {
            let mut input = TextInputWindow::new_embedded(window, cx);
            input.set_placeholder("OpenAI / DeepSeek / Ollama");
            input
        });
        let ocr_base_url_input = cx.new(|cx| {
            let mut input = TextInputWindow::new_embedded(window, cx);
            input.set_placeholder("https://api.openai.com/v1");
            input
        });
        let ocr_model_input = cx.new(|cx| {
            let mut input = TextInputWindow::new_embedded(window, cx);
            input.set_placeholder("gpt-4o-mini");
            input
        });
        let ocr_api_key_input = cx.new(|cx| {
            let mut input = TextInputWindow::new_embedded(window, cx);
            input.set_placeholder("sk-...");
            input.set_masked(true);
            input.set_clear_sentinel_on_focus(true);
            input
        });
        let ocr_prompt_rows = build_prompt_entries(&settings.cloud_ocr.custom_prompts, cx);

        let sub_ret = cx.subscribe_in(
            &retention_input,
            window,
            |this, _entity, event: &TextInputEvent, window, cx| {
                if matches!(event, TextInputEvent::Submitted(_)) {
                    this.handle_data_action(DataAction::ApplyCustomRetention, window, cx);
                }
            },
        );
        let sub_timeout = cx.subscribe_in(
            &timeout_input,
            window,
            |this, _entity, event: &TextInputEvent, window, cx| {
                if matches!(event, TextInputEvent::Submitted(_)) {
                    this.handle_data_action(DataAction::ApplyCustomTimeout, window, cx);
                }
            },
        );

        Self {
            active_section: SettingsSection::General,
            panel_shortcut_draft: settings.shortcut.clone(),
            ocr_shortcut_draft: settings.ocr_shortcut.clone(),
            recording_target: None,
            ocr_language: "auto".to_string(),
            storage_stats: StorageStats::default(),
            selected_ocr_profile_id: None,
            settings,
            theme_mode: ThemeMode::System,
            accessibility_granted: cfg!(target_os = "windows"),
            screen_recording_granted: cfg!(target_os = "windows"),
            release_channel: "stable".to_string(),
            updater_state: UpdaterState::Idle,
            retention_input,
            timeout_input,
            ocr_name_input,
            ocr_base_url_input,
            ocr_model_input,
            ocr_api_key_input,
            ocr_prompt_rows,
            shortcuts_feedback: None,
            data_feedback: None,
            permissions_feedback: None,
            ocr_feedback: None,
            bootstrap_loaded: false,
            model_install_state: ModelInstallState::Unknown,
            model_status_cache: None,
            model_focus: ModelInstallFocusHandles::new(cx),
            user_modified_settings: false,
            data_feedback_seq: 0,
            ocr_feedback_seq: 0,
            shortcuts_feedback_seq: 0,
            focus_handle,
            commands: None,
            before_install_hook: None,
            _subscriptions: vec![sub_ret, sub_timeout],
        }
    }

    pub fn set_runtime_handles(
        &mut self,
        commands: Option<AppCommands>,
        before_install_hook: Option<BeforeInstallHook>,
    ) {
        self.commands = commands;
        self.before_install_hook = before_install_hook;
    }

    /// 打开设置窗后异步加载配置快照、系统权限状态，并在权限页激活时轮询刷新授权结果。
    pub fn start_runtime_bootstrap(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cmds) = self.commands.clone() else {
            return;
        };

        let snap_task = cmds.snapshot();
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(snap) = snap_task.await {
                let _ = this.update(cx, |view, cx| {
                    view.apply_snapshot(snap, cx);
                });
            }
        })
        .detach();

        let perm_task = cmds.permission_snapshot();
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(snap) = perm_task.await {
                let _ = this.update(cx, |view, cx| {
                    view.apply_permission_snapshot(snap, cx);
                });
            }
        })
        .detach();

        let poll_cmds = cmds;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let should_poll = match this.update(cx, |view, _cx| {
                view.active_section == SettingsSection::Permissions
            }) {
                Ok(active) => active,
                Err(_) => break,
            };
            if !should_poll {
                continue;
            }
            if let Ok(snap) = poll_cmds.permission_snapshot().await {
                if this
                    .update(cx, |view, cx| view.apply_permission_snapshot(snap, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn apply_snapshot(&mut self, snap: CoreSnapshot, cx: &mut Context<Self>) {
        self.storage_stats = StorageStats {
            total_clips: snap.page.all_count,
            text_clips: snap.page.text_count,
            image_clips: snap.page.image_count,
            category_count: snap.categories.len(),
        };
        self.bootstrap_loaded = true;

        if !self.user_modified_settings {
            self.settings = snap.settings;
            self.panel_shortcut_draft = self.settings.shortcut.clone();
            self.ocr_shortcut_draft = self.settings.ocr_shortcut.clone();
            self.ocr_language = snap
                .ocr_language_preference
                .unwrap_or_else(|| "auto".to_string());

            let ret_str = self.settings.retention_days.to_string();
            let timeout_str = self.settings.append_copy_timeout_minutes.to_string();
            self.retention_input
                .update(cx, |input, cx| input.set_text(&ret_str, cx));
            self.timeout_input
                .update(cx, |input, cx| input.set_text(&timeout_str, cx));

            self.sync_ocr_form_from_settings(cx);
        }
        cx.notify();
    }

    pub fn apply_permission_snapshot(&mut self, snap: PermissionSnapshot, cx: &mut Context<Self>) {
        let next_ax = snap.accessibility.is_granted();
        let next_sr = snap.screen_recording.is_granted();
        if self.accessibility_granted != next_ax || self.screen_recording_granted != next_sr {
            self.accessibility_granted = next_ax;
            self.screen_recording_granted = next_sr;
            cx.notify();
        }
    }

    fn sync_ocr_form_from_settings(&mut self, cx: &mut Context<Self>) {
        self.ocr_prompt_rows = build_prompt_entries(&self.settings.cloud_ocr.custom_prompts, cx);

        let preferred_id = self
            .selected_ocr_profile_id
            .as_deref()
            .filter(|id| {
                self.settings
                    .cloud_ocr
                    .openai_profiles
                    .iter()
                    .any(|p| p.id == *id)
            })
            .or_else(|| {
                let active = self.settings.cloud_ocr.active_openai_profile_id.as_str();
                (!active.is_empty()
                    && self
                        .settings
                        .cloud_ocr
                        .openai_profiles
                        .iter()
                        .any(|p| p.id == active))
                .then_some(active)
            })
            .or_else(|| {
                self.settings
                    .cloud_ocr
                    .openai_profiles
                    .first()
                    .map(|p| p.id.as_str())
            })
            .map(str::to_string);

        if let Some(pid) = preferred_id {
            self.load_profile_into_inputs(&pid, cx);
        } else {
            self.selected_ocr_profile_id = None;
            self.ocr_name_input
                .update(cx, |input, cx| input.set_text("", cx));
            self.ocr_base_url_input
                .update(cx, |input, cx| input.set_text("", cx));
            self.ocr_model_input
                .update(cx, |input, cx| input.set_text("", cx));
            self.ocr_api_key_input
                .update(cx, |input, cx| input.set_text("", cx));
        }
    }

    fn load_profile_into_inputs(&mut self, profile_id: &str, cx: &mut Context<Self>) {
        let Some(profile) = self
            .settings
            .cloud_ocr
            .openai_profiles
            .iter()
            .find(|p| p.id == profile_id)
            .cloned()
        else {
            return;
        };
        self.selected_ocr_profile_id = Some(profile.id);
        self.ocr_name_input
            .update(cx, |input, cx| input.set_text(&profile.name, cx));
        self.ocr_base_url_input
            .update(cx, |input, cx| input.set_text(&profile.base_url, cx));
        self.ocr_model_input
            .update(cx, |input, cx| input.set_text(&profile.model, cx));
        let key_display = if profile.has_api_key || !profile.api_key.is_empty() {
            MASKED_SECRET_SENTINEL
        } else {
            ""
        };
        self.ocr_api_key_input
            .update(cx, |input, cx| input.set_text(key_display, cx));
    }

    pub fn select_section(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        if self.active_section == SettingsSection::Shortcuts
            && section != SettingsSection::Shortcuts
            && self.recording_target.take().is_some()
        {
            if let Some(ref cmds) = self.commands {
                std::mem::drop(cmds.set_hotkeys_enabled(true));
            }
        }
        self.active_section = section;
        if section == SettingsSection::Permissions {
            if let Some(cmds) = self.commands.clone() {
                let task = cmds.permission_snapshot();
                cx.spawn(async move |this, cx| {
                    if let Ok(snap) = task.await {
                        let _ =
                            this.update(cx, |view, cx| view.apply_permission_snapshot(snap, cx));
                    }
                })
                .detach();
            }
        }
        if section == SettingsSection::Ocr {
            self.on_model_event(ModelInstallEvent::SectionEntered, cx);
        }
        cx.notify();
    }

    pub fn set_updater_state(&mut self, state: UpdaterState, cx: &mut Context<Self>) {
        self.updater_state = state;
        cx.notify();
    }

    /// 测试接缝：直接注入模型卡片状态并重绘（生产路径走 `SectionEntered`）。
    pub fn set_model_install_state(&mut self, state: ModelInstallState, cx: &mut Context<Self>) {
        if let ModelInstallState::Ready(status) = &state {
            self.model_status_cache = Some(status.clone());
        }
        self.model_install_state = state;
        cx.notify();
    }

    /// 运行模型卡片 reducer 并执行其副作用。
    fn on_model_event(&mut self, event: ModelInstallEvent, cx: &mut Context<Self>) {
        if let ModelInstallEvent::StatusLoaded(ref status) = event {
            self.model_status_cache = Some(status.clone());
        }
        let effect = reduce_model_install(&mut self.model_install_state, event);
        cx.notify();
        if let Some(effect) = effect {
            self.run_model_effect(effect, cx);
        }
    }

    /// 执行 reducer 副作用：拉取状态 / 后台安装（250ms 定时器轮询进度）/ 后台删除。
    fn run_model_effect(&mut self, effect: ModelInstallEffect, cx: &mut Context<Self>) {
        let Some(cmds) = self.commands.clone() else {
            return;
        };
        let mode = self.settings.ocr_mode;
        match effect {
            ModelInstallEffect::LoadStatus => {
                let task = cmds.ocr_model_status(mode);
                cx.spawn(async move |this, cx| {
                    if let Ok(status) = task.await {
                        let _ = this.update(cx, |view, cx| {
                            view.on_model_event(ModelInstallEvent::StatusLoaded(status), cx);
                        });
                    }
                })
                .detach();
            }
            ModelInstallEffect::StartInstall => {
                // 进度共享槽：安装线程写入，UI 侧每 250ms 读一次并派发 Progress。
                let progress = Arc::new(Mutex::new((0_u64, 0_u64)));
                let done = Arc::new(AtomicBool::new(false));
                let sink = Arc::clone(&progress);
                let on_progress = Arc::new(move |read: u64, total: u64| {
                    if let Ok(mut guard) = sink.lock() {
                        *guard = (read, total);
                    }
                });
                let task = cmds.install_ocr_models(mode, on_progress);
                let completion_done = Arc::clone(&done);
                cx.spawn(async move |this, cx| {
                    let outcome = task.await;
                    completion_done.store(true, Ordering::SeqCst);
                    let _ = this.update(cx, |view, cx| match outcome {
                        Ok(_) => view.on_model_event(ModelInstallEvent::Succeeded, cx),
                        Err(err) => {
                            view.on_model_event(ModelInstallEvent::Failed(err.to_string()), cx)
                        }
                    });
                })
                .detach();
                let poll_progress = Arc::clone(&progress);
                let poll_done = Arc::clone(&done);
                cx.spawn(async move |this, cx| loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(250))
                        .await;
                    if poll_done.load(Ordering::SeqCst) {
                        break;
                    }
                    let (read, total) = match poll_progress.lock() {
                        Ok(guard) => *guard,
                        Err(_) => break,
                    };
                    let Ok(keep_polling) = this.update(cx, |view, cx| {
                        if matches!(
                            view.model_install_state,
                            ModelInstallState::Installing { .. }
                        ) {
                            view.on_model_event(ModelInstallEvent::Progress(read, total), cx);
                            true
                        } else {
                            false
                        }
                    }) else {
                        break;
                    };
                    if !keep_polling {
                        break;
                    }
                })
                .detach();
            }
            ModelInstallEffect::StartRemove => {
                let task = cmds.remove_ocr_models(mode);
                cx.spawn(async move |this, cx| {
                    let outcome = task.await;
                    let _ = this.update(cx, |view, cx| match outcome {
                        Ok(()) => view.on_model_event(ModelInstallEvent::Removed, cx),
                        Err(_) => {
                            // 删除失败：退回未知态并重新拉取真实状态（确认标记随之清除）
                            view.model_install_state = ModelInstallState::Unknown;
                            view.run_model_effect(ModelInstallEffect::LoadStatus, cx);
                        }
                    });
                })
                .detach();
            }
        }
    }

    /// 取消删除确认：恢复到最近一次加载的真实状态（无缓存则重新查询）。
    fn cancel_model_confirm(&mut self, cx: &mut Context<Self>) {
        match self.model_status_cache.clone() {
            Some(status) => {
                self.model_install_state = ModelInstallState::Ready(status);
                cx.notify();
            }
            None => {
                self.model_install_state = ModelInstallState::Unknown;
                cx.notify();
                self.run_model_effect(ModelInstallEffect::LoadStatus, cx);
            }
        }
    }

    fn is_zh(&self) -> bool {
        matches!(self.settings.language, Language::System | Language::ZhCn)
    }

    pub fn handle_data_action(
        &mut self,
        action: DataAction,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let zh = self.is_zh();
        match action {
            DataAction::SetRetentionDays(days) => {
                self.persist_retention_days(days, cx);
            }
            DataAction::ApplyCustomRetention => {
                let raw = self.retention_input.read(cx).text().trim().to_string();
                match raw
                    .parse::<i64>()
                    .ok()
                    .and_then(|v| clean_retention_days(v).ok())
                {
                    Some(days) => self.persist_retention_days(days, cx),
                    None => {
                        self.data_feedback_seq = self.data_feedback_seq.wrapping_add(1);
                        self.data_feedback = Some((
                            false,
                            if zh {
                                format!(
                                    "请输入 {RETENTION_MIN_DAYS} 到 {RETENTION_MAX_DAYS} 之间的整数天数"
                                )
                            } else {
                                format!(
                                    "Enter an integer between {RETENTION_MIN_DAYS} and {RETENTION_MAX_DAYS} days"
                                )
                            },
                        ));
                        cx.notify();
                    }
                }
            }
            DataAction::SetAppendTimeout(mins) => {
                self.persist_append_timeout(mins, cx);
            }
            DataAction::ApplyCustomTimeout => {
                let raw = self.timeout_input.read(cx).text().trim().to_string();
                match raw
                    .parse::<i64>()
                    .ok()
                    .and_then(|v| clean_append_copy_timeout_minutes(v).ok())
                {
                    Some(mins) => self.persist_append_timeout(mins, cx),
                    None => {
                        self.data_feedback_seq = self.data_feedback_seq.wrapping_add(1);
                        self.data_feedback = Some((
                            false,
                            if zh {
                                format!(
                                    "请输入 {APPEND_COPY_TIMEOUT_MIN_MINUTES} 到 {APPEND_COPY_TIMEOUT_MAX_MINUTES} 之间的整数分钟"
                                )
                            } else {
                                format!(
                                    "Enter an integer between {APPEND_COPY_TIMEOUT_MIN_MINUTES} and {APPEND_COPY_TIMEOUT_MAX_MINUTES} min"
                                )
                            },
                        ));
                        cx.notify();
                    }
                }
            }
        }
    }

    fn persist_retention_days(&mut self, days: i64, cx: &mut Context<Self>) {
        let zh = self.is_zh();
        self.data_feedback_seq = self.data_feedback_seq.wrapping_add(1);
        let seq = self.data_feedback_seq;
        let days = match clean_retention_days(days) {
            Ok(v) => v,
            Err(msg) => {
                self.data_feedback = Some((false, msg));
                cx.notify();
                return;
            }
        };
        self.user_modified_settings = true;
        self.settings.retention_days = days;
        let text = days.to_string();
        self.retention_input
            .update(cx, |input, cx| input.set_text(&text, cx));
        let ok_msg = if zh {
            format!("已保存：历史保留 {days} 天")
        } else {
            format!("Saved: retain history for {days} days")
        };

        if let Some(cmds) = self.commands.clone() {
            let task = cmds.update_settings(SettingsPatch {
                retention_days: Some(days),
                ..Default::default()
            });
            cx.spawn(async move |this, cx| {
                let outcome = task.await;
                let _ = this.update(cx, |view, cx| {
                    if view.data_feedback_seq != seq {
                        return;
                    }
                    match outcome {
                        Ok(settings) => {
                            view.settings = settings;
                            view.data_feedback = Some((true, ok_msg));
                            cx.notify();
                        }
                        Err(err) => {
                            view.data_feedback = Some((false, err.to_string()));
                            cx.notify();
                        }
                    }
                });
            })
            .detach();
        } else {
            self.data_feedback = Some((true, ok_msg));
            cx.notify();
        }
    }

    fn persist_append_timeout(&mut self, mins: i64, cx: &mut Context<Self>) {
        let zh = self.is_zh();
        self.data_feedback_seq = self.data_feedback_seq.wrapping_add(1);
        let seq = self.data_feedback_seq;
        let mins = match clean_append_copy_timeout_minutes(mins) {
            Ok(v) => v,
            Err(msg) => {
                self.data_feedback = Some((false, msg));
                cx.notify();
                return;
            }
        };
        self.user_modified_settings = true;
        self.settings.append_copy_timeout_minutes = mins;
        let text = mins.to_string();
        self.timeout_input
            .update(cx, |input, cx| input.set_text(&text, cx));
        let ok_msg = if zh {
            format!("已保存：追加复制 {mins} 分钟无操作自动关闭")
        } else {
            format!("Saved: append copy timeout {mins} min")
        };

        if let Some(cmds) = self.commands.clone() {
            let task = cmds.update_settings(SettingsPatch {
                append_copy_timeout_minutes: Some(mins),
                ..Default::default()
            });
            cx.spawn(async move |this, cx| {
                let outcome = task.await;
                let _ = this.update(cx, |view, cx| {
                    if view.data_feedback_seq != seq {
                        return;
                    }
                    match outcome {
                        Ok(settings) => {
                            view.settings = settings;
                            view.data_feedback = Some((true, ok_msg));
                            cx.notify();
                        }
                        Err(err) => {
                            view.data_feedback = Some((false, err.to_string()));
                            cx.notify();
                        }
                    }
                });
            })
            .detach();
        } else {
            self.data_feedback = Some((true, ok_msg));
            cx.notify();
        }
    }

    pub fn handle_permissions_action(
        &mut self,
        action: PermissionsAction,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let zh = self.is_zh();
        let Some(cmds) = self.commands.clone() else {
            match action {
                PermissionsAction::Refresh => {
                    self.permissions_feedback = Some((
                        true,
                        if zh {
                            "已刷新权限状态"
                        } else {
                            "Permissions refreshed"
                        }
                        .to_string(),
                    ));
                }
                PermissionsAction::Request(PermissionKind::Accessibility) => {
                    self.accessibility_granted = true;
                    self.permissions_feedback = Some((
                        true,
                        if zh {
                            "辅助功能权限已授权"
                        } else {
                            "Accessibility granted"
                        }
                        .to_string(),
                    ));
                }
                PermissionsAction::Request(PermissionKind::ScreenRecording) => {
                    self.screen_recording_granted = true;
                    self.permissions_feedback = Some((
                        true,
                        if zh {
                            "屏幕录制权限已授权"
                        } else {
                            "Screen Recording granted"
                        }
                        .to_string(),
                    ));
                }
                PermissionsAction::OpenSettings(_) => {
                    self.permissions_feedback = Some((
                        true,
                        if zh {
                            "已请求打开系统隐私设置"
                        } else {
                            "Opened system privacy settings"
                        }
                        .to_string(),
                    ));
                }
            }
            cx.notify();
            return;
        };

        match action {
            PermissionsAction::Refresh => {
                let task = cmds.permission_snapshot();
                cx.spawn(async move |this, cx| {
                    let outcome = task.await;
                    let _ = this.update(cx, |view, cx| match outcome {
                        Ok(snap) => {
                            view.accessibility_granted = snap.accessibility.is_granted();
                            view.screen_recording_granted = snap.screen_recording.is_granted();
                            view.permissions_feedback = Some((
                                true,
                                if zh {
                                    "已刷新系统权限状态"
                                } else {
                                    "System permission status refreshed"
                                }
                                .to_string(),
                            ));
                            cx.notify();
                        }
                        Err(err) => {
                            view.permissions_feedback = Some((false, err.to_string()));
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            PermissionsAction::Request(kind) => {
                let task = cmds.request_permission(kind);
                cx.spawn(async move |this, cx| {
                    let outcome = task.await;
                    let _ = this.update(cx, |view, cx| match outcome {
                        Ok(snap) => {
                            view.accessibility_granted = snap.accessibility.is_granted();
                            view.screen_recording_granted = snap.screen_recording.is_granted();
                            let granted = match kind {
                                PermissionKind::Accessibility => snap.accessibility.is_granted(),
                                PermissionKind::ScreenRecording => {
                                    snap.screen_recording.is_granted()
                                }
                            };
                            let msg = if granted {
                                if zh {
                                    "权限已授予并生效"
                                } else {
                                    "Permission granted"
                                }
                            } else if zh {
                                "已触发系统授权提示，请在系统设置中勾选 iPaste 后等待自动刷新"
                            } else {
                                "System prompt triggered; enable iPaste in System Settings"
                            };
                            view.permissions_feedback = Some((granted, msg.to_string()));
                            cx.notify();
                        }
                        Err(err) => {
                            view.permissions_feedback = Some((false, err.to_string()));
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            PermissionsAction::OpenSettings(kind) => {
                let task = cmds.open_permission_settings(kind);
                cx.spawn(async move |this, cx| {
                    let outcome = task.await;
                    let _ = this.update(cx, |view, cx| match outcome {
                        Ok(()) => {
                            view.permissions_feedback = Some((
                                true,
                                if zh {
                                    "已打开系统设置页面，授权后将自动更新状态"
                                } else {
                                    "Opened system settings; status refreshes automatically"
                                }
                                .to_string(),
                            ));
                            cx.notify();
                        }
                        Err(err) => {
                            view.permissions_feedback = Some((false, err.to_string()));
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
    }

    pub fn handle_ocr_action(
        &mut self,
        action: OcrAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let zh = self.is_zh();
        match action {
            OcrAction::SetEngine(engine) => {
                self.ocr_feedback_seq = self.ocr_feedback_seq.wrapping_add(1);
                let seq = self.ocr_feedback_seq;
                self.user_modified_settings = true;
                self.settings.ocr_engine = engine;
                let ok_msg = if zh {
                    "已切换默认 OCR 引擎"
                } else {
                    "Default OCR engine updated"
                }
                .to_string();
                if let Some(cmds) = self.commands.clone() {
                    let task = cmds.update_settings(SettingsPatch {
                        ocr_engine: Some(engine),
                        ..Default::default()
                    });
                    cx.spawn(async move |this, cx| {
                        let outcome = task.await;
                        let _ = this.update(cx, |view, cx| {
                            if view.ocr_feedback_seq != seq {
                                return;
                            }
                            match outcome {
                                Ok(settings) => {
                                    view.settings = settings;
                                    view.ocr_feedback = Some((true, ok_msg));
                                    cx.notify();
                                }
                                Err(err) => {
                                    view.ocr_feedback = Some((false, err.to_string()));
                                    cx.notify();
                                }
                            }
                        });
                    })
                    .detach();
                } else {
                    self.ocr_feedback = Some((true, ok_msg));
                    cx.notify();
                }
            }
            OcrAction::SetMode(mode) => {
                self.ocr_feedback_seq = self.ocr_feedback_seq.wrapping_add(1);
                let seq = self.ocr_feedback_seq;
                self.user_modified_settings = true;
                self.settings.ocr_mode = mode;
                let ok_msg = if zh {
                    "已更新本地识别精度"
                } else {
                    "Local OCR precision updated"
                }
                .to_string();
                if let Some(cmds) = self.commands.clone() {
                    let task = cmds.update_settings(SettingsPatch {
                        ocr_mode: Some(mode),
                        ..Default::default()
                    });
                    cx.spawn(async move |this, cx| {
                        let outcome = task.await;
                        let _ = this.update(cx, |view, cx| {
                            if view.ocr_feedback_seq != seq {
                                return;
                            }
                            match outcome {
                                Ok(settings) => {
                                    view.settings = settings;
                                    view.ocr_feedback = Some((true, ok_msg));
                                    cx.notify();
                                }
                                Err(err) => {
                                    view.ocr_feedback = Some((false, err.to_string()));
                                    cx.notify();
                                }
                            }
                        });
                    })
                    .detach();
                } else {
                    self.ocr_feedback = Some((true, ok_msg));
                    cx.notify();
                }
            }
            OcrAction::SetLanguage(lang) => {
                self.ocr_feedback_seq = self.ocr_feedback_seq.wrapping_add(1);
                let seq = self.ocr_feedback_seq;
                let cleaned = match clean_ocr_language_preference(&lang) {
                    Ok(v) => v,
                    Err(msg) => {
                        self.ocr_feedback = Some((false, msg));
                        cx.notify();
                        return;
                    }
                };
                self.user_modified_settings = true;
                self.ocr_language = cleaned.clone();
                let ok_msg = if zh {
                    "已保存 OCR 识别语言偏好"
                } else {
                    "OCR recognition language saved"
                }
                .to_string();
                if let Some(cmds) = self.commands.clone() {
                    let task = cmds.update_ocr_language_preference(cleaned);
                    cx.spawn(async move |this, cx| {
                        let outcome = task.await;
                        let _ = this.update(cx, |view, cx| {
                            if view.ocr_feedback_seq != seq {
                                return;
                            }
                            match outcome {
                                Ok(saved) => {
                                    view.ocr_language = saved;
                                    view.ocr_feedback = Some((true, ok_msg));
                                    cx.notify();
                                }
                                Err(err) => {
                                    view.ocr_feedback = Some((false, err.to_string()));
                                    cx.notify();
                                }
                            }
                        });
                    })
                    .detach();
                } else {
                    self.ocr_feedback = Some((true, ok_msg));
                    cx.notify();
                }
            }
            OcrAction::StartNewProfile => {
                self.ocr_feedback_seq = self.ocr_feedback_seq.wrapping_add(1);
                self.selected_ocr_profile_id = None;
                self.ocr_name_input
                    .update(cx, |input, cx| input.set_text("", cx));
                self.ocr_base_url_input
                    .update(cx, |input, cx| input.set_text("", cx));
                self.ocr_model_input
                    .update(cx, |input, cx| input.set_text("", cx));
                self.ocr_api_key_input
                    .update(cx, |input, cx| input.set_text("", cx));
                self.ocr_feedback = None;
                let fh = self.ocr_base_url_input.read(cx).focus_handle(cx);
                window.focus(&fh);
                cx.notify();
            }
            OcrAction::SelectProfile(profile_id) => {
                self.ocr_feedback_seq = self.ocr_feedback_seq.wrapping_add(1);
                self.load_profile_into_inputs(&profile_id, cx);
                self.ocr_feedback = None;
                cx.notify();
            }
            OcrAction::SetActiveProfile(profile_id) => {
                self.ocr_feedback_seq = self.ocr_feedback_seq.wrapping_add(1);
                let seq = self.ocr_feedback_seq;
                self.user_modified_settings = true;
                if let Some(cmds) = self.commands.clone() {
                    let task = cmds.set_openai_ocr_active_profile(profile_id.clone());
                    cx.spawn(async move |this, cx| {
                        let outcome = task.await;
                        let _ = this.update(cx, |view, cx| {
                            if view.ocr_feedback_seq != seq {
                                return;
                            }
                            match outcome {
                                Ok(settings) => {
                                    view.settings = settings;
                                    view.selected_ocr_profile_id = Some(profile_id);
                                    view.sync_ocr_form_from_settings(cx);
                                    view.ocr_feedback = Some((
                                        true,
                                        if zh {
                                            "已切换 OpenAI OCR 主接口"
                                        } else {
                                            "Primary OpenAI OCR endpoint updated"
                                        }
                                        .to_string(),
                                    ));
                                    cx.notify();
                                }
                                Err(err) => {
                                    view.ocr_feedback = Some((false, err.to_string()));
                                    cx.notify();
                                }
                            }
                        });
                    })
                    .detach();
                } else {
                    self.settings.cloud_ocr.active_openai_profile_id = profile_id;
                    cx.notify();
                }
            }
            OcrAction::DeleteProfile(profile_id) => {
                self.ocr_feedback_seq = self.ocr_feedback_seq.wrapping_add(1);
                let seq = self.ocr_feedback_seq;
                self.user_modified_settings = true;
                if let Some(cmds) = self.commands.clone() {
                    let task = cmds.delete_openai_ocr_profile(profile_id.clone());
                    cx.spawn(async move |this, cx| {
                        let outcome = task.await;
                        let _ = this.update(cx, |view, cx| {
                            if view.ocr_feedback_seq != seq {
                                return;
                            }
                            match outcome {
                                Ok(settings) => {
                                    view.settings = settings;
                                    if view.selected_ocr_profile_id.as_deref() == Some(&profile_id)
                                    {
                                        view.selected_ocr_profile_id = None;
                                    }
                                    view.sync_ocr_form_from_settings(cx);
                                    view.ocr_feedback = Some((
                                        true,
                                        if zh {
                                            "已删除接口配置"
                                        } else {
                                            "Endpoint profile deleted"
                                        }
                                        .to_string(),
                                    ));
                                    cx.notify();
                                }
                                Err(err) => {
                                    view.ocr_feedback = Some((false, err.to_string()));
                                    cx.notify();
                                }
                            }
                        });
                    })
                    .detach();
                } else {
                    self.settings
                        .cloud_ocr
                        .openai_profiles
                        .retain(|p| p.id != profile_id);
                    self.sync_ocr_form_from_settings(cx);
                    cx.notify();
                }
            }
            OcrAction::SetPromptRole { index, role } => {
                if let Some(entry) = self.ocr_prompt_rows.get_mut(index) {
                    let normalized = normalize_prompt_role(&role);
                    entry.role = normalized.to_string();
                    entry.input.update(cx, |inp, cx| {
                        inp.set_min_lines(min_lines_for_role(normalized));
                        inp.set_placeholder(placeholder_for_role(normalized));
                        cx.notify();
                    });
                    self.user_modified_settings = true;
                    cx.notify();
                }
            }
            OcrAction::AddPrompt => {
                let role = "user".to_string();
                let input = cx.new(|cx| {
                    let mut inp = TextInputWindow::new_embedded_detached(cx);
                    inp.set_multiline(true);
                    inp.set_min_lines(min_lines_for_role(&role));
                    inp.set_placeholder(placeholder_for_role(&role));
                    inp
                });
                let fh = input.read(cx).focus_handle(cx);
                self.ocr_prompt_rows.push(OcrPromptEntry { role, input });
                self.user_modified_settings = true;
                window.focus(&fh);
                cx.notify();
            }
            OcrAction::RemovePrompt(index) => {
                if self.ocr_prompt_rows.len() > 1 && index < self.ocr_prompt_rows.len() {
                    self.ocr_prompt_rows.remove(index);
                    self.user_modified_settings = true;
                    cx.notify();
                }
            }
            OcrAction::ResetPrompts => {
                self.ocr_feedback_seq = self.ocr_feedback_seq.wrapping_add(1);
                self.user_modified_settings = true;
                self.ocr_prompt_rows = build_prompt_entries(&default_openai_ocr_prompts(), cx);
                self.ocr_feedback = Some((
                    true,
                    if zh {
                        "已恢复默认提示词，点击「保存提示词」生效"
                    } else {
                        "Default prompts restored; click Save Prompts to persist"
                    }
                    .to_string(),
                ));
                cx.notify();
            }
            OcrAction::SavePrompts => {
                self.ocr_feedback_seq = self.ocr_feedback_seq.wrapping_add(1);
                let seq = self.ocr_feedback_seq;
                self.user_modified_settings = true;
                let prompts = self.collect_prompt_messages(cx);

                if let Some(cmds) = self.commands.clone() {
                    let task = cmds.save_openai_ocr_prompts(prompts);
                    cx.spawn(async move |this, cx| {
                        let outcome = task.await;
                        let _ = this.update(cx, |view, cx| {
                            if view.ocr_feedback_seq != seq {
                                return;
                            }
                            match outcome {
                                Ok(settings) => {
                                    view.settings = settings;
                                    view.ocr_prompt_rows = build_prompt_entries(
                                        &view.settings.cloud_ocr.custom_prompts,
                                        cx,
                                    );
                                    view.ocr_feedback = Some((
                                        true,
                                        if zh {
                                            "已保存识别提示词"
                                        } else {
                                            "Recognition prompts saved"
                                        }
                                        .to_string(),
                                    ));
                                    cx.notify();
                                }
                                Err(err) => {
                                    view.ocr_feedback = Some((false, err.to_string()));
                                    cx.notify();
                                }
                            }
                        });
                    })
                    .detach();
                } else {
                    self.settings.cloud_ocr.custom_prompts = prompts.clone();
                    self.ocr_prompt_rows = build_prompt_entries(&prompts, cx);
                    self.ocr_feedback = Some((
                        true,
                        if zh {
                            "已保存识别提示词"
                        } else {
                            "Recognition prompts saved"
                        }
                        .to_string(),
                    ));
                    cx.notify();
                }
            }
            OcrAction::ClearAllProfiles => {
                self.ocr_feedback_seq = self.ocr_feedback_seq.wrapping_add(1);
                let seq = self.ocr_feedback_seq;
                self.user_modified_settings = true;
                if let Some(cmds) = self.commands.clone() {
                    let task = cmds.clear_openai_ocr_config();
                    cx.spawn(async move |this, cx| {
                        let outcome = task.await;
                        let _ = this.update(cx, |view, cx| {
                            if view.ocr_feedback_seq != seq {
                                return;
                            }
                            match outcome {
                                Ok(settings) => {
                                    view.settings = settings;
                                    view.selected_ocr_profile_id = None;
                                    view.sync_ocr_form_from_settings(cx);
                                    view.ocr_feedback = Some((
                                        true,
                                        if zh {
                                            "已清空全部 OpenAI OCR 端点配置"
                                        } else {
                                            "All OpenAI OCR profiles cleared"
                                        }
                                        .to_string(),
                                    ));
                                    cx.notify();
                                }
                                Err(err) => {
                                    view.ocr_feedback = Some((false, err.to_string()));
                                    cx.notify();
                                }
                            }
                        });
                    })
                    .detach();
                } else {
                    self.settings.cloud_ocr.openai_profiles.clear();
                    self.settings.cloud_ocr.active_openai_profile_id.clear();
                    self.settings.cloud_ocr.configured = false;
                    self.selected_ocr_profile_id = None;
                    self.sync_ocr_form_from_settings(cx);
                    cx.notify();
                }
            }
            OcrAction::SaveProfile => {
                self.ocr_feedback_seq = self.ocr_feedback_seq.wrapping_add(1);
                let seq = self.ocr_feedback_seq;
                self.user_modified_settings = true;
                let profile = OpenaiOcrProfile {
                    id: self.selected_ocr_profile_id.clone().unwrap_or_default(),
                    name: self.ocr_name_input.read(cx).text().trim().to_string(),
                    base_url: self.ocr_base_url_input.read(cx).text().trim().to_string(),
                    model: self.ocr_model_input.read(cx).text().trim().to_string(),
                    api_key: self.ocr_api_key_input.read(cx).text().trim().to_string(),
                    has_api_key: false,
                };
                let prompts = self.collect_prompt_messages(cx);

                if let Some(cmds) = self.commands.clone() {
                    let task = cmds.save_openai_ocr_profile(profile, Some(prompts));
                    cx.spawn(async move |this, cx| {
                        let outcome = task.await;
                        let _ = this.update(cx, |view, cx| {
                            if view.ocr_feedback_seq != seq {
                                return;
                            }
                            match outcome {
                                Ok(settings) => {
                                    view.settings = settings;
                                    if view.selected_ocr_profile_id.is_none() {
                                        view.selected_ocr_profile_id = view
                                            .settings
                                            .cloud_ocr
                                            .openai_profiles
                                            .last()
                                            .map(|p| p.id.clone());
                                    }
                                    // 用脱敏后的设置回填表单，确保明文 API Key 立即从 UI 内存清零
                                    view.sync_ocr_form_from_settings(cx);
                                    view.ocr_feedback = Some((
                                        true,
                                        if zh {
                                            "已保存 OpenAI OCR 配置（密钥已安全存入系统凭据库）"
                                        } else {
                                            "OpenAI OCR profile saved (API key stored in OS keyring)"
                                        }
                                        .to_string(),
                                    ));
                                    cx.notify();
                                }
                                Err(err) => {
                                    view.ocr_feedback = Some((false, err.to_string()));
                                    cx.notify();
                                }
                            }
                        });
                    })
                    .detach();
                } else {
                    self.ocr_feedback = Some((
                        false,
                        if zh {
                            "离线预览模式未连接存储后端"
                        } else {
                            "Offline preview without store backend"
                        }
                        .to_string(),
                    ));
                    cx.notify();
                }
            }
            OcrAction::InstallModels => {
                self.on_model_event(ModelInstallEvent::InstallRequested, cx);
            }
            OcrAction::RemoveModels => {
                self.on_model_event(ModelInstallEvent::RemoveRequested, cx);
            }
        }
    }

    pub fn handle_shortcuts_action(
        &mut self,
        action: ShortcutsAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            ShortcutsAction::StartRecording(target) => {
                let was_recording = self.recording_target.is_some();
                self.shortcuts_feedback_seq = self.shortcuts_feedback_seq.wrapping_add(1);
                self.recording_target = Some(target);
                self.shortcuts_feedback = None;
                window.focus(&self.focus_handle);
                if !was_recording {
                    if let Some(ref cmds) = self.commands {
                        std::mem::drop(cmds.set_hotkeys_enabled(false));
                    }
                }
                cx.notify();
            }
            ShortcutsAction::CancelRecording => {
                if self.recording_target.take().is_some() {
                    self.shortcuts_feedback_seq = self.shortcuts_feedback_seq.wrapping_add(1);
                    if let Some(ref cmds) = self.commands {
                        std::mem::drop(cmds.set_hotkeys_enabled(true));
                    }
                    cx.notify();
                }
            }
            ShortcutsAction::RestoreDefault(target) => {
                if self.recording_target.take().is_some() {
                    if let Some(ref cmds) = self.commands {
                        std::mem::drop(cmds.set_hotkeys_enabled(true));
                    }
                }
                match target {
                    ShortcutTarget::Panel => {
                        self.panel_shortcut_draft = DEFAULT_SHORTCUT.to_string();
                    }
                    ShortcutTarget::Ocr => {
                        self.ocr_shortcut_draft = DEFAULT_OCR_SHORTCUT.to_string();
                    }
                }
                self.persist_shortcut(target, cx);
            }
            ShortcutsAction::Save(target) => {
                if self.recording_target.take().is_some() {
                    if let Some(ref cmds) = self.commands {
                        std::mem::drop(cmds.set_hotkeys_enabled(true));
                    }
                }
                self.persist_shortcut(target, cx);
            }
        }
    }

    fn persist_shortcut(&mut self, target: ShortcutTarget, cx: &mut Context<Self>) {
        let zh = self.is_zh();
        self.shortcuts_feedback_seq = self.shortcuts_feedback_seq.wrapping_add(1);
        let seq = self.shortcuts_feedback_seq;
        let (draft, other_saved) = match target {
            ShortcutTarget::Panel => (
                self.panel_shortcut_draft.clone(),
                self.settings.ocr_shortcut.as_str(),
            ),
            ShortcutTarget::Ocr => (
                self.ocr_shortcut_draft.clone(),
                self.settings.shortcut.as_str(),
            ),
        };
        let cleaned = match clean_shortcut_portable(draft) {
            Ok(v) => v,
            Err(msg) => {
                self.shortcuts_feedback = Some((false, msg));
                cx.notify();
                return;
            }
        };
        if shortcuts_conflict(&cleaned, other_saved) {
            self.shortcuts_feedback = Some((
                false,
                if zh {
                    "主面板快捷键与截图 OCR 快捷键不能相同"
                } else {
                    "Panel shortcut and OCR shortcut cannot be identical"
                }
                .to_string(),
            ));
            cx.notify();
            return;
        }
        self.user_modified_settings = true;

        let ok_msg = if zh {
            format!("快捷键已保存并注册：{cleaned}")
        } else {
            format!("Shortcut saved: {cleaned}")
        };

        if let Some(cmds) = self.commands.clone() {
            let task = match target {
                ShortcutTarget::Panel => cmds.update_main_shortcut(cleaned),
                ShortcutTarget::Ocr => cmds.update_ocr_shortcut(cleaned),
            };
            cx.spawn(async move |this, cx| {
                let outcome = task.await;
                let _ = this.update(cx, |view, cx| {
                    if view.shortcuts_feedback_seq != seq {
                        return;
                    }
                    match outcome {
                        Ok(settings) => {
                            view.panel_shortcut_draft = settings.shortcut.clone();
                            view.ocr_shortcut_draft = settings.ocr_shortcut.clone();
                            view.settings = settings;
                            view.shortcuts_feedback = Some((true, ok_msg));
                            cx.notify();
                        }
                        Err(err) => {
                            view.shortcuts_feedback = Some((false, err.to_string()));
                            cx.notify();
                        }
                    }
                });
            })
            .detach();
        } else {
            match target {
                ShortcutTarget::Panel => {
                    self.settings.shortcut = cleaned.clone();
                    self.panel_shortcut_draft = cleaned;
                }
                ShortcutTarget::Ocr => {
                    self.settings.ocr_shortcut = cleaned.clone();
                    self.ocr_shortcut_draft = cleaned;
                }
            }
            self.shortcuts_feedback = Some((true, ok_msg));
            cx.notify();
        }
    }

    pub fn handle_key_down(
        &mut self,
        ev: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key_lower = ev.keystroke.key.to_ascii_lowercase();
        if (key_lower == "escape" || key_lower == "esc")
            && self.active_section == SettingsSection::Ocr
            && matches!(self.model_install_state, ModelInstallState::ConfirmRemove)
        {
            self.cancel_model_confirm(cx);
            cx.stop_propagation();
            return;
        }
        let Some(target) = self.recording_target else {
            return;
        };
        let key_lower = ev.keystroke.key.to_ascii_lowercase();
        if key_lower == "escape" || key_lower == "esc" {
            self.shortcuts_feedback_seq = self.shortcuts_feedback_seq.wrapping_add(1);
            self.recording_target = None;
            if let Some(ref cmds) = self.commands {
                std::mem::drop(cmds.set_hotkeys_enabled(true));
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }

        if let Some(recorded) = format_recorded_keystroke(ev) {
            self.shortcuts_feedback_seq = self.shortcuts_feedback_seq.wrapping_add(1);
            match target {
                ShortcutTarget::Panel => self.panel_shortcut_draft = recorded.clone(),
                ShortcutTarget::Ocr => self.ocr_shortcut_draft = recorded.clone(),
            }
            self.recording_target = None;
            if let Some(ref cmds) = self.commands {
                std::mem::drop(cmds.set_hotkeys_enabled(true));
            }
            let zh = self.is_zh();
            self.shortcuts_feedback = Some((
                true,
                if zh {
                    format!("已录制 {recorded}，点击「保存」使其生效")
                } else {
                    format!("Recorded {recorded}; click Save to apply")
                },
            ));
            cx.stop_propagation();
            cx.notify();
        } else {
            let is_modifier_only = matches!(
                key_lower.as_str(),
                "control"
                    | "ctrl"
                    | "shift"
                    | "alt"
                    | "option"
                    | "meta"
                    | "super"
                    | "platform"
                    | "command"
                    | "cmd"
                    | "win"
                    | "windows"
                    | "function"
                    | "fn"
            );
            if !is_modifier_only {
                self.shortcuts_feedback_seq = self.shortcuts_feedback_seq.wrapping_add(1);
                let zh = self.is_zh();
                self.shortcuts_feedback = Some((
                    false,
                    if zh {
                        "请同时按下修饰键（Ctrl / Cmd / Alt / Shift）与主键"
                    } else {
                        "Press a modifier (Ctrl / Cmd / Alt / Shift) together with a key"
                    }
                    .to_string(),
                ));
                cx.notify();
            }
            cx.stop_propagation();
        }
    }
}

fn normalize_prompt_role(role: &str) -> &'static str {
    if role.trim().eq_ignore_ascii_case("system") {
        "system"
    } else {
        "user"
    }
}

fn min_lines_for_role(role: &str) -> usize {
    if role.eq_ignore_ascii_case("system") {
        3
    } else {
        2
    }
}

fn placeholder_for_role(role: &str) -> &'static str {
    if role.eq_ignore_ascii_case("system") {
        "输入系统提示词（例如输出要求、排版约束）..."
    } else {
        "输入用户提示词（支持 {recognition_language} 占位符）..."
    }
}

fn build_prompt_entries(
    messages: &[CloudOcrPromptMessage],
    cx: &mut Context<SettingsWindow>,
) -> Vec<OcrPromptEntry> {
    let source = if messages.is_empty() {
        default_openai_ocr_prompts()
    } else {
        messages.to_vec()
    };
    source
        .into_iter()
        .map(|msg| {
            let role = normalize_prompt_role(&msg.role).to_string();
            let input = cx.new(|cx| {
                let mut inp = TextInputWindow::new_embedded_detached(cx);
                inp.set_multiline(true);
                inp.set_min_lines(min_lines_for_role(&role));
                inp.set_placeholder(placeholder_for_role(&role));
                inp.set_text(&msg.content, cx);
                inp
            });
            OcrPromptEntry { role, input }
        })
        .collect()
}

impl SettingsWindow {
    fn collect_prompt_messages(&self, cx: &App) -> Vec<CloudOcrPromptMessage> {
        let collected: Vec<CloudOcrPromptMessage> = self
            .ocr_prompt_rows
            .iter()
            .filter_map(|entry| {
                let content = entry.input.read(cx).text().trim().to_string();
                if content.is_empty() {
                    return None;
                }
                Some(CloudOcrPromptMessage {
                    role: normalize_prompt_role(&entry.role).to_string(),
                    content,
                })
            })
            .collect();
        if collected.is_empty() {
            default_openai_ocr_prompts()
        } else {
            collected
        }
    }
}

pub fn default_masked_settings() -> AppSettings {
    AppSettings {
        shortcut: DEFAULT_SHORTCUT.to_string(),
        ocr_shortcut: DEFAULT_OCR_SHORTCUT.to_string(),
        retention_days: DEFAULT_RETENTION_DAYS,
        append_copy_timeout_minutes: DEFAULT_APPEND_COPY_TIMEOUT_MINUTES,
        panel_open_behavior: PanelOpenBehavior::History,
        panel_layout: PanelLayout::Top,
        ocr_mode: OcrMode::Fast,
        ocr_engine: OcrEngine::Local,
        language: Language::System,
        cloud: CloudSettings {
            api_address: String::new(),
            api_key: String::new(),
            enabled: false,
            last_connected_at: None,
        },
        cloud_ocr: CloudOcrSettings {
            openai_base_url: String::new(),
            openai_model: String::new(),
            openai_api_key: String::new(),
            openai_profiles: Vec::new(),
            active_openai_profile_id: String::new(),
            custom_prompts: default_openai_ocr_prompts(),
            configured: false,
        },
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let system_dark = matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        let theme = self.theme_mode.resolve(system_dark);
        let strings = strings_for(self.settings.language);

        // 同步所有嵌入式表单输入框的明暗主题令牌
        for input in [
            &self.retention_input,
            &self.timeout_input,
            &self.ocr_name_input,
            &self.ocr_base_url_input,
            &self.ocr_model_input,
            &self.ocr_api_key_input,
        ] {
            input.update(cx, |inp, _cx| inp.sync_theme(theme));
        }
        for row in &self.ocr_prompt_rows {
            row.input.update(cx, |inp, _cx| inp.sync_theme(theme));
        }

        let nav_items = [
            (
                SettingsSection::General,
                "sliders",
                strings.settings_general,
            ),
            (
                SettingsSection::Shortcuts,
                "keyboard",
                strings.settings_shortcuts,
            ),
            (SettingsSection::Data, "database", strings.settings_data),
            (
                SettingsSection::Permissions,
                "shield",
                strings.settings_permissions,
            ),
            (SettingsSection::Ocr, "scan-text", strings.settings_ocr),
            (
                SettingsSection::CloudSync,
                "cloud",
                strings.settings_cloud_sync,
            ),
            (SettingsSection::About, "info", strings.settings_about),
        ];

        let settings_entity = cx.entity().downgrade();
        let update_hook = self.before_install_hook.clone();
        let content = match self.active_section {
            SettingsSection::General => render_general_section(
                &self.settings,
                self.theme_mode,
                strings,
                theme,
                move |action, _window, cx| {
                    let _ = settings_entity.update(cx, |win, cx| {
                        let mut patch = SettingsPatch::default();
                        match action {
                            GeneralAction::SetThemeMode(mode) => win.theme_mode = mode,
                            GeneralAction::SetLayout(layout) => {
                                win.settings.panel_layout = layout;
                                patch.panel_layout = Some(layout);
                            }
                            GeneralAction::SetLanguage(lang) => {
                                win.settings.language = lang;
                                patch.language = Some(lang);
                            }
                            GeneralAction::SetOpenBehavior(b) => {
                                win.settings.panel_open_behavior = b;
                                patch.panel_open_behavior = Some(b);
                            }
                        }
                        if patch != SettingsPatch::default() {
                            if let Some(ref cmds) = win.commands {
                                std::mem::drop(cmds.update_settings(patch));
                            }
                        }
                        cx.notify();
                    });
                },
            )
            .into_any_element(),
            SettingsSection::Shortcuts => render_shortcuts_section(
                &self.settings,
                ShortcutsView {
                    panel_draft: &self.panel_shortcut_draft,
                    ocr_draft: &self.ocr_shortcut_draft,
                    recording: self.recording_target,
                    feedback: self.shortcuts_feedback.as_ref(),
                },
                strings,
                theme,
                move |action, window, cx| {
                    let _ = settings_entity.update(cx, |win, cx| {
                        win.handle_shortcuts_action(action, window, cx);
                    });
                },
            )
            .into_any_element(),
            SettingsSection::Data => {
                let retention_focused = self
                    .retention_input
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window);
                let timeout_focused = self
                    .timeout_input
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window);
                render_data_section(
                    &self.settings,
                    DataFormView {
                        retention_input: self.retention_input.clone(),
                        retention_focused,
                        timeout_input: self.timeout_input.clone(),
                        timeout_focused,
                        stats: self.storage_stats,
                        feedback: self.data_feedback.as_ref(),
                    },
                    strings,
                    theme,
                    move |action, window, cx| {
                        let _ = settings_entity.update(cx, |win, cx| {
                            win.handle_data_action(action, window, cx);
                        });
                    },
                )
                .into_any_element()
            }
            SettingsSection::Permissions => render_permissions_section(
                self.accessibility_granted,
                self.screen_recording_granted,
                self.settings.language,
                self.permissions_feedback.as_ref(),
                strings,
                theme,
                move |action, window, cx| {
                    let _ = settings_entity.update(cx, |win, cx| {
                        win.handle_permissions_action(action, window, cx);
                    });
                },
            )
            .into_any_element(),
            SettingsSection::Ocr => {
                let focused_field = if self
                    .ocr_name_input
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
                {
                    Some(OcrField::Name)
                } else if self
                    .ocr_base_url_input
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
                {
                    Some(OcrField::BaseUrl)
                } else if self
                    .ocr_model_input
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
                {
                    Some(OcrField::Model)
                } else if self
                    .ocr_api_key_input
                    .read(cx)
                    .focus_handle(cx)
                    .is_focused(window)
                {
                    Some(OcrField::ApiKey)
                } else {
                    self.ocr_prompt_rows
                        .iter()
                        .enumerate()
                        .find_map(|(idx, row)| {
                            row.input
                                .read(cx)
                                .focus_handle(cx)
                                .is_focused(window)
                                .then_some(OcrField::Prompt(idx))
                        })
                };

                let prompt_rows: Vec<OcrPromptRowView> = self
                    .ocr_prompt_rows
                    .iter()
                    .map(|row| OcrPromptRowView {
                        role: row.role.clone(),
                        input: row.input.clone(),
                    })
                    .collect();

                let model_focused_handle = window.focused(cx);
                render_ocr_section(
                    &self.settings,
                    OcrFormView {
                        ocr_language: &self.ocr_language,
                        selected_profile_id: self.selected_ocr_profile_id.as_deref(),
                        name_input: self.ocr_name_input.clone(),
                        base_url_input: self.ocr_base_url_input.clone(),
                        model_input: self.ocr_model_input.clone(),
                        api_key_input: self.ocr_api_key_input.clone(),
                        prompt_rows: &prompt_rows,
                        focused_field,
                        feedback: self.ocr_feedback.as_ref(),
                        model_install: &self.model_install_state,
                        model_focus: &self.model_focus,
                        focused_handle: model_focused_handle,
                    },
                    strings,
                    theme,
                    move |action, window, cx| {
                        let _ = settings_entity.update(cx, |win, cx| {
                            win.handle_ocr_action(action, window, cx);
                        });
                    },
                )
                .into_any_element()
            }
            SettingsSection::CloudSync => {
                render_cloud_sync_section(&self.settings, strings, theme).into_any_element()
            }
            SettingsSection::About => render_about_section(
                env!("CARGO_PKG_VERSION"),
                &self.release_channel,
                &self.updater_state,
                self.settings.language,
                strings,
                theme,
                move |_window, cx| {
                    open_update_dialog_window_with_hook(cx, update_hook.clone());
                },
            )
            .into_any_element(),
        };

        div()
            .size_full()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .font_family(ui_font_family())
            .bg(theme.bg_app)
            .flex()
            .flex_row()
            .overflow_hidden()
            // 左侧 Hairline 导航栏
            .child(
                div()
                    .w(px(196.))
                    .h_full()
                    .flex_shrink_0()
                    .border_r_1()
                    .border_color(theme.border_hairline)
                    .bg(theme.bg_app)
                    .px(px(10.))
                    .py(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .child(
                        div()
                            .px(px(6.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .size(px(24.))
                                    .rounded(px(CONTROL_RADIUS))
                                    .bg(theme.accent_fill)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(icon("clipboard", 13.0, theme.on_accent_fill)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_1)
                                            .child(strings.settings_title),
                                    )
                                    .child(
                                        div()
                                            .font_family(mono_font_family())
                                            .text_size(px(10.))
                                            .text_color(theme.text_3)
                                            .child(format!(
                                                "iPaste v{}",
                                                env!("CARGO_PKG_VERSION")
                                            )),
                                    ),
                            ),
                    )
                    .child(div().flex().flex_col().gap(px(2.)).children(
                        nav_items.into_iter().map(|(sec, icon_name, label)| {
                            let active = self.active_section == sec;
                            let fg = if active {
                                theme.accent_strong
                            } else {
                                theme.text_2
                            };
                            let hover_bg = if active {
                                theme.row_selected
                            } else {
                                theme.surface_hover
                            };
                            div()
                                .relative()
                                .w_full()
                                .h(px(34.))
                                .px(px(10.))
                                .rounded(px(CONTROL_RADIUS))
                                .cursor_pointer()
                                .bg(if active {
                                    theme.row_selected
                                } else {
                                    gpui::rgba(0x00000000)
                                })
                                .hover(move |s| s.bg(hover_bg))
                                .flex()
                                .items_center()
                                .gap(px(9.))
                                .text_size(px(12.5))
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(fg)
                                .when(active, |el| {
                                    el.child(
                                        div()
                                            .absolute()
                                            .left_0()
                                            .top(px(7.))
                                            .bottom(px(7.))
                                            .w(px(SPINE_WIDTH))
                                            .rounded_full()
                                            .bg(theme.accent),
                                    )
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _ev, _window, cx| {
                                        this.select_section(sec, cx);
                                    }),
                                )
                                .child(icon(icon_name, 14.0, fg))
                                .child(label)
                        }),
                    )),
            )
            // 右侧可滚动设置内容区
            .child(
                div()
                    .id("settings-content-scroll")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .bg(theme.surface)
                    .p(px(20.))
                    .overflow_y_scroll()
                    .child(content),
            )
    }
}
