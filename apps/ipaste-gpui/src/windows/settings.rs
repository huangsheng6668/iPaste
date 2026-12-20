//! GPUI 设置窗口壳（原生标题栏，2px 青绿激活脊线侧栏；脱敏 `AppSettings`，无明文凭据）。

use gpui::{div, prelude::*, px, Context, IntoElement, MouseButton, Render, Window};
use ipaste_core::model::{
    AppSettings, CloudOcrSettings, CloudSettings, Language, OcrEngine, OcrMode, PanelLayout,
    PanelOpenBehavior,
};
use ipaste_core::util::{
    DEFAULT_APPEND_COPY_TIMEOUT_MINUTES, DEFAULT_OCR_SHORTCUT, DEFAULT_RETENTION_DAYS,
    DEFAULT_SHORTCUT,
};
use ipaste_updater::service::UpdaterState;

use crate::i18n::strings_for;
use crate::theme::{ThemeMode, SPINE_WIDTH};
use crate::views::settings::about::render_about_section;
use crate::views::settings::cloud_sync::render_cloud_sync_section;
use crate::views::settings::data::render_data_section;
use crate::views::settings::general::render_general_section;
use crate::views::settings::ocr::render_ocr_section;
use crate::views::settings::permissions::render_permissions_section;
use crate::views::settings::shortcuts::render_shortcuts_section;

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

pub struct SettingsWindow {
    pub active_section: SettingsSection,
    pub settings: AppSettings,
    pub theme_mode: ThemeMode,
    pub accessibility_granted: bool,
    pub screen_recording_granted: bool,
    pub release_channel: String,
    pub updater_state: UpdaterState,
}

impl SettingsWindow {
    pub fn new(_window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self {
            active_section: SettingsSection::General,
            settings: default_masked_settings(),
            theme_mode: ThemeMode::System,
            accessibility_granted: false,
            screen_recording_granted: false,
            release_channel: "native-gpui-preview".to_string(),
            updater_state: UpdaterState::Idle,
        }
    }

    pub fn select_section(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        self.active_section = section;
        cx.notify();
    }

    pub fn set_updater_state(&mut self, state: UpdaterState, cx: &mut Context<Self>) {
        self.updater_state = state;
        cx.notify();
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
            custom_prompts: Vec::new(),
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

        let nav_items = [
            (SettingsSection::General, strings.settings_general),
            (SettingsSection::Shortcuts, strings.settings_shortcuts),
            (SettingsSection::Data, strings.settings_data),
            (SettingsSection::Permissions, strings.settings_permissions),
            (SettingsSection::Ocr, strings.settings_ocr),
            (SettingsSection::CloudSync, strings.settings_cloud_sync),
            (SettingsSection::About, strings.settings_about),
        ];

        let content = match self.active_section {
            SettingsSection::General => {
                render_general_section(&self.settings, self.theme_mode, strings, theme)
                    .into_any_element()
            }
            SettingsSection::Shortcuts => {
                render_shortcuts_section(&self.settings, strings, theme).into_any_element()
            }
            SettingsSection::Data => {
                render_data_section(&self.settings, strings, theme).into_any_element()
            }
            SettingsSection::Permissions => render_permissions_section(
                self.accessibility_granted,
                self.screen_recording_granted,
                strings,
                theme,
            )
            .into_any_element(),
            SettingsSection::Ocr => {
                render_ocr_section(&self.settings, strings, theme).into_any_element()
            }
            SettingsSection::CloudSync => {
                render_cloud_sync_section(&self.settings, strings, theme).into_any_element()
            }
            SettingsSection::About => render_about_section(
                env!("CARGO_PKG_VERSION"),
                &self.release_channel,
                &self.updater_state,
                strings,
                theme,
            )
            .into_any_element(),
        };

        div()
            .size_full()
            .bg(theme.bg_app)
            .flex()
            .flex_row()
            .child(
                div()
                    .w(px(168.))
                    .h_full()
                    .border_r_1()
                    .border_color(theme.border_hairline)
                    .bg(theme.surface)
                    .py(px(10.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .children(nav_items.into_iter().map(|(sec, label)| {
                        let active = self.active_section == sec;
                        div()
                            .px(px(12.))
                            .py(px(7.))
                            .cursor_pointer()
                            .border_l(px(if active { SPINE_WIDTH } else { 0.0 }))
                            .border_color(theme.accent)
                            .bg(if active {
                                theme.row_selected
                            } else {
                                theme.surface
                            })
                            .text_size(px(12.))
                            .text_color(if active {
                                theme.accent_strong
                            } else {
                                theme.text_2
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _ev, _window, cx| {
                                    this.select_section(sec, cx);
                                }),
                            )
                            .child(label)
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .bg(theme.surface)
                    .p(px(16.))
                    .child(content),
            )
    }
}
