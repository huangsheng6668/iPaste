//! GPUI 设置窗口壳（196px 图标侧栏 + 独立 2px 青绿脊线 + 实时交互通用配置；脱敏 `AppSettings`，无明文凭据）。

use gpui::{div, prelude::*, px, Context, FontWeight, IntoElement, MouseButton, Render, Window};
use ipaste_core::model::{
    AppSettings, CloudOcrSettings, CloudSettings, Language, OcrEngine, OcrMode, PanelLayout,
    PanelOpenBehavior, SettingsPatch,
};
use ipaste_core::util::{
    DEFAULT_APPEND_COPY_TIMEOUT_MINUTES, DEFAULT_OCR_SHORTCUT, DEFAULT_RETENTION_DAYS,
    DEFAULT_SHORTCUT,
};
use ipaste_updater::service::UpdaterState;

use crate::app::open_update_dialog_window_with_hook;
use crate::assets::icon;
use crate::i18n::strings_for;
use crate::services::AppCommands;
use crate::theme::{mono_font_family, ui_font_family, ThemeMode, CONTROL_RADIUS, SPINE_WIDTH};
use crate::views::settings::about::render_about_section;
use crate::views::settings::cloud_sync::render_cloud_sync_section;
use crate::views::settings::data::render_data_section;
use crate::views::settings::general::{render_general_section, GeneralAction};
use crate::views::settings::ocr::render_ocr_section;
use crate::views::settings::permissions::render_permissions_section;
use crate::views::settings::shortcuts::render_shortcuts_section;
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

pub struct SettingsWindow {
    pub active_section: SettingsSection,
    pub settings: AppSettings,
    pub theme_mode: ThemeMode,
    pub accessibility_granted: bool,
    pub screen_recording_granted: bool,
    pub release_channel: String,
    pub updater_state: UpdaterState,
    commands: Option<AppCommands>,
    before_install_hook: Option<BeforeInstallHook>,
}

impl SettingsWindow {
    pub fn new(_window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self {
            active_section: SettingsSection::General,
            settings: default_masked_settings(),
            theme_mode: ThemeMode::System,
            accessibility_granted: false,
            screen_recording_granted: false,
            release_channel: "stable".to_string(),
            updater_state: UpdaterState::Idle,
            commands: None,
            before_install_hook: None,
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
            SettingsSection::Shortcuts => {
                render_shortcuts_section(&self.settings, strings, theme).into_any_element()
            }
            SettingsSection::Data => {
                render_data_section(&self.settings, strings, theme).into_any_element()
            }
            SettingsSection::Permissions => render_permissions_section(
                self.accessibility_granted,
                self.screen_recording_granted,
                self.settings.language,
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
            // 右侧设置内容区
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .bg(theme.surface)
                    .p(px(20.))
                    .overflow_hidden()
                    .child(content),
            )
    }
}
