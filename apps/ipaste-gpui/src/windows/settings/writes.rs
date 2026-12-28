//! 设置命令在同一个 worker 上依次执行，但 GPUI 可以先处理后一个回执。
//! 成功返回的完整快照已包含此前的成功写入。只在其上叠加尚未确认的后续改动。
use super::{App, AppSettings, Context, GeneralAction, SettingsPatch, SettingsWindow};
use crate::services::UiTask;
use ipaste_core::error::AppError;

pub(super) struct Writes<T, P> {
    confirmed: T,
    confirmed_id: u64,
    last_id: u64,
    pending: Vec<(u64, P)>,
}

impl<T: Clone, P> Writes<T, P> {
    pub(super) fn new(confirmed: T) -> Self {
        Self {
            confirmed,
            confirmed_id: 0,
            last_id: 0,
            pending: Vec::new(),
        }
    }

    pub(super) fn bootstrap(&mut self, value: T) {
        if self.confirmed_id == 0 {
            self.confirmed = value;
        }
    }

    pub(super) fn start(&mut self, patch: P) -> u64 {
        self.last_id += 1;
        self.pending.push((self.last_id, patch));
        self.last_id
    }

    pub(super) fn settle(&mut self, id: u64, saved: Option<&T>) {
        if id <= self.confirmed_id {
            return;
        }
        if let Some(saved) = saved {
            self.confirmed_id = id;
            self.confirmed.clone_from(saved);
            self.pending.retain(|(pending, _)| *pending > id);
        } else {
            // 仅撤回失败的改动。若先前的写入仍在等待回执，其乐观值仍然有效。
            self.pending.retain(|(pending, _)| *pending != id);
        }
    }
}

impl Writes<AppSettings, SettingsPatch> {
    pub(super) fn current(&self) -> AppSettings {
        let mut settings = self.confirmed.clone();
        for (_, patch) in &self.pending {
            if let Some(v) = patch.language {
                settings.language = v;
            }
            if let Some(v) = patch.panel_layout {
                settings.panel_layout = v;
            }
            if let Some(v) = patch.panel_open_behavior {
                settings.panel_open_behavior = v;
            }
            if let Some(v) = patch.retention_days {
                settings.retention_days = v;
            }
            if let Some(v) = patch.append_copy_timeout_minutes {
                settings.append_copy_timeout_minutes = v;
            }
            if let Some(v) = patch.ocr_mode {
                settings.ocr_mode = v;
            }
            if let Some(v) = patch.ocr_engine {
                settings.ocr_engine = v;
            }
        }
        settings
    }
}

impl Writes<String, String> {
    pub(super) fn current(&self) -> String {
        self.pending
            .last()
            .map(|(_, v)| v)
            .unwrap_or(&self.confirmed)
            .clone()
    }
}

pub(super) enum PatchFeedback {
    General(u64),
    Data(u64, String),
    Ocr(u64, String),
}

impl SettingsWindow {
    pub fn handle_general_action(&mut self, action: GeneralAction, cx: &mut Context<Self>) {
        let mut patch = SettingsPatch::default();
        match action {
            GeneralAction::LoginItem(requested) => return self.update_login_item(requested, cx),
            GeneralAction::SetThemeMode(mode) => {
                self.theme_mode = mode;
                cx.notify();
                return;
            }
            GeneralAction::SetLayout(layout) => patch.panel_layout = Some(layout),
            GeneralAction::SetLanguage(lang) => patch.language = Some(lang),
            GeneralAction::SetOpenBehavior(behavior) => patch.panel_open_behavior = Some(behavior),
        }
        self.general_feedback_seq = self.general_feedback_seq.wrapping_add(1);
        self.general_feedback = None;
        self.persist_patch(patch, PatchFeedback::General(self.general_feedback_seq), cx);
    }

    pub(super) fn persist_patch(
        &mut self,
        patch: SettingsPatch,
        feedback: PatchFeedback,
        cx: &mut Context<Self>,
    ) {
        let Some(cmds) = self.commands.clone() else {
            // 纯 UI 预览没有后台回执，直接以当前表单为基准。
            self.writes = Writes::new(self.settings.clone());
            let id = self.writes.start(patch);
            let settings = self.writes.current();
            self.writes.settle(id, Some(&settings));
            self.accept_settings(settings, cx);
            self.patch_feedback(feedback, None);
            cx.notify();
            return;
        };
        let task = cmds.update_settings(patch.clone());
        self.submit_settings(task, patch, cx, move |view, result, _| {
            view.patch_feedback(feedback, result.err().map(|err| err.to_string()));
        });
    }

    fn patch_feedback(&mut self, feedback: PatchFeedback, error: Option<String>) {
        let message = |ok, err: Option<String>| match err {
            Some(err) => (false, err),
            None => (true, ok),
        };
        match feedback {
            PatchFeedback::General(id) if self.general_feedback_seq == id => {
                self.general_feedback = error.map(|err| (false, err));
            }
            PatchFeedback::Data(id, ok) if self.data_feedback_seq == id => {
                self.data_feedback = Some(message(ok, error))
            }
            PatchFeedback::Ocr(id, ok) if self.ocr_feedback_seq == id => {
                self.ocr_feedback = Some(message(ok, error))
            }
            _ => {}
        }
    }

    /// 数据与提示分别处理。提示过期不代表数据库写入也已失效。
    pub(super) fn submit_settings(
        &mut self,
        task: UiTask<AppSettings>,
        patch: SettingsPatch,
        cx: &mut Context<Self>,
        completed: impl FnOnce(&mut Self, Result<AppSettings, AppError>, &mut Context<Self>) + 'static,
    ) {
        let id = self.writes.start(patch);
        self.accept_settings(self.writes.current(), cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |view, cx| {
                view.writes.settle(id, outcome.as_ref().ok());
                view.accept_settings(view.writes.current(), cx);
                completed(view, outcome, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn submit_ocr_write(
        &mut self,
        task: UiTask<AppSettings>,
        message: &'static str,
        cx: &mut Context<Self>,
        on_success: impl FnOnce(&mut Self, AppSettings, &mut Context<Self>) + 'static,
    ) {
        self.ocr_feedback_seq = self.ocr_feedback_seq.wrapping_add(1);
        self.ocr_feedback = None;
        let seq = self.ocr_feedback_seq;
        self.submit_settings(
            task,
            SettingsPatch::default(),
            cx,
            move |view, outcome, cx| {
                let feedback = match outcome {
                    Ok(settings) => {
                        on_success(view, settings, cx);
                        (true, message.to_string())
                    }
                    Err(err) => (false, err.to_string()),
                };
                if seq == view.ocr_feedback_seq {
                    view.ocr_feedback = Some(feedback);
                }
            },
        );
    }

    pub(super) fn profile_revisions(&self, cx: &App) -> [u64; 4] {
        [
            &self.ocr_name_input,
            &self.ocr_base_url_input,
            &self.ocr_model_input,
            &self.ocr_api_key_input,
        ]
        .map(|input| input.read(cx).text_revision())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::windows::settings::default_masked_settings;
    use ipaste_core::model::{Language, OcrMode};

    #[test]
    fn early_snapshot_pending_patches_and_out_of_order_successes_merge() {
        let mut base = default_masked_settings();
        let mut writes = Writes::new(base.clone());
        let a = writes.start(SettingsPatch {
            language: Some(Language::En),
            ..Default::default()
        });
        let b = writes.start(SettingsPatch {
            ocr_mode: Some(OcrMode::Best),
            ..Default::default()
        });
        base.retention_days = 18;
        writes.bootstrap(base.clone());
        let latest = writes.current();
        assert_eq!(latest.retention_days, 18);
        assert_eq!(latest.ocr_mode, OcrMode::Best);
        assert_eq!(latest.language, Language::En);
        writes.settle(b, Some(&latest));
        base.language = Language::En;
        writes.settle(a, Some(&base));
        writes.bootstrap(base);
        assert_eq!(writes.current(), latest);
        assert!(writes.pending.is_empty());
    }

    #[test]
    fn failed_writes_restore_the_confirmed_value_in_either_order() {
        for order in [[1, 2], [2, 1]] {
            let mut writes = Writes::new("auto".to_owned());
            writes.start("ja".to_owned());
            writes.start("en".to_owned());
            writes.settle(order[0], None);
            assert_eq!(writes.current(), if order[0] == 1 { "en" } else { "ja" });
            writes.settle(order[1], None);
            assert_eq!(writes.current(), "auto");
        }
    }

    #[test]
    fn older_success_does_not_clobber_an_unconfirmed_field() {
        let mut settings = default_masked_settings();
        let mut writes = Writes::new(settings.clone());
        let first = writes.start(SettingsPatch {
            retention_days: Some(14),
            ..Default::default()
        });
        let second = writes.start(SettingsPatch {
            ocr_mode: Some(OcrMode::Best),
            ..Default::default()
        });
        settings.retention_days = 14;
        writes.settle(first, Some(&settings));
        assert_eq!(writes.current().ocr_mode, OcrMode::Best);
        writes.settle(second, None);
        assert_eq!(writes.current(), settings);
    }

    #[gpui::test]
    fn permission_timer_is_scoped_to_the_visible_section(cx: &mut gpui::TestAppContext) {
        use crate::windows::settings::SettingsSection;
        let dir = tempfile::tempdir().unwrap();
        let app = crate::app::start_preview_context(dir.path().to_owned()).unwrap();
        let (settings, win) = cx.add_window_view(SettingsWindow::new);
        win.update(|_, cx| {
            settings.update(cx, |view, cx| {
                view.set_runtime_handles(Some(app.commands()), None);
                assert!(view.permission_poll.is_none());
                for _ in 0..100 {
                    view.select_section(SettingsSection::Permissions, cx);
                    assert!(view.permission_poll.is_some());
                    view.select_section(SettingsSection::General, cx);
                    assert!(view.permission_poll.is_none());
                }
            });
        });
        win.run_until_parked();
        app.shutdown();
    }
}
