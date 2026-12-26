//! 独立截图 OCR 结果窗口：接收选区 PNG，运行识别，完成后把文本写入剪贴板。
//!
//! 状态归 [`OcrUiState`]（纯 reducer [`reduce_ocr_ui`]，世代门控）；本窗口只负责
//! 运行 reducer 产生的副作用：
//!
//! - `StartRecognition` → 保存本次识别的取消标志并后台调用 `recognize_ocr_cancellable`；
//! - `CancelJob` → 置位在途取消标志（关闭窗口、切换引擎/语言、显式取消）；
//! - `WriteClipboard` → `copy_text`。
//!
//! 关闭路径（「关闭」按钮、Esc、标题栏关闭）都先置位在途取消标志再派发 `CloseWindow`；
//! reducer 的世代门控保证迟到的结果永远不会写剪贴板。

use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{
    div, prelude::*, px, App, Context, FocusHandle, Focusable, FontWeight, IntoElement,
    KeyDownEvent, Render, Window,
};
use ipaste_core::model::{AppSettings, Language, OcrEngine};
use ipaste_ocr::types::{OcrEngineId, OcrError, OcrLanguage, OcrResult};

use crate::ocr_state::{reduce_ocr_ui, OcrUiEffect, OcrUiEvent, OcrUiState};
use crate::services::AppCommands;
use crate::theme::{ui_font_family, ThemeMode, ThemeTokens};
use crate::views::ocr::engine_select::{
    engine_is_wired, engine_not_available_message, render_engine_select, EngineSelectCallback,
    WIRED_ENGINES,
};
use crate::views::ocr::language_select::{render_language_select_with, LanguageSelectCallback};
use crate::views::ocr::result_panel::{
    ocr_result_strings, render_result_panel, OcrResultFocusHandles, OcrResultPanelAction,
    OcrResultStrings,
};
use crate::views::ocr::token_layer::render_token_layer;
use crate::windows::update_dialog::BeforeInstallHook;

/// 结果窗默认尺寸（`open_ocr_result_window` 使用）。
pub const OCR_RESULT_DEFAULT_WIDTH: f32 = 640.;
pub const OCR_RESULT_DEFAULT_HEIGHT: f32 = 520.;

/// 结果窗动作：由窗口层解释并运行副作用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OcrResultAction {
    Copy,
    Close,
    OpenSettings,
    SelectEngine(OcrEngineId),
    SelectLanguage(OcrLanguage),
}

/// 引擎选择在窗口层的前置判定：已接线的引擎交给 reducer；未接线的引擎不发起识别，
/// 只返回要显示的错误文案（`None` 表示可以正常派发）。
pub fn unwired_engine_error(engine: OcrEngineId, zh: bool) -> Option<String> {
    if engine_is_wired(engine) {
        None
    } else {
        Some(engine_not_available_message(zh))
    }
}

/// 设置里的默认引擎 → OCR 调度用的引擎标识（两种枚举的变体一一对应）。
pub fn engine_id_of(engine: OcrEngine) -> OcrEngineId {
    match engine {
        OcrEngine::Local => OcrEngineId::Local,
        OcrEngine::Manga => OcrEngineId::Manga,
        OcrEngine::Openai => OcrEngineId::Openai,
    }
}

pub struct OcrResultWindow {
    pub state: OcrUiState,
    pub theme_mode: ThemeMode,
    commands: Option<AppCommands>,
    settings: AppSettings,
    before_install_hook: Option<BeforeInstallHook>,
    /// 最近一次开始识别所用的选区 PNG（切换引擎/语言时用它重跑）。
    png: Option<Vec<u8>>,
    /// 在途识别的取消标志：识别开始时创建，任何取消或关闭路径都置位。
    in_flight: Option<Arc<AtomicBool>>,
    /// 缺模型错误：只由类型化的 `OcrError::ModelNotInstalled` 置位（不从文案推断）。
    pub missing_models: bool,
    /// 根视图与各控件的焦点句柄（Tab 顺序见 `OcrResultFocusHandles`）。
    pub focus: OcrResultFocusHandles,
}

fn fresh_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    format!("screenshot-{nanos}")
}

/// 命令层失败（非引擎错误）转成带 `error` 的结果，交由 reducer 按世代处理。
fn failed_result(generation: u64, engine: OcrEngineId, message: String) -> OcrResult {
    OcrResult {
        generation,
        text: String::new(),
        detected_languages: Vec::new(),
        engine_id: engine,
        words: Vec::new(),
        error: Some(OcrError::EngineFailed(message)),
    }
}

impl OcrResultWindow {
    /// 无运行时句柄的壳：只驱动 reducer，不启动识别也不写剪贴板（测试与预览用）。
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::build(
            None,
            crate::windows::settings::default_masked_settings(),
            None,
            window,
            cx,
        )
    }

    /// 接入真实命令层的构造：识别、复制、打开设置都走 `commands`。
    pub fn new_with_runtime(
        commands: AppCommands,
        settings: AppSettings,
        before_install_hook: Option<BeforeInstallHook>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(Some(commands), settings, before_install_hook, window, cx)
    }

    fn build(
        commands: Option<AppCommands>,
        settings: AppSettings,
        before_install_hook: Option<BeforeInstallHook>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = OcrResultFocusHandles::new(cx);
        // 按键只送达已聚焦元素：创建时聚焦根视图，Esc 与 Tab 才能到达结果窗。
        window.focus(&focus.root);
        // 标题栏关闭：置位在途取消标志后放行关闭（回调直接拿到本视图，无需再借 App）。
        let view = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            if let Some(view) = view.upgrade() {
                let _window = window;
                view.update(cx, |view, cx| view.prepare_to_close(cx));
            }
            true
        });
        Self {
            // 截图结果窗沿用设置里选中的默认引擎：用户选了 OpenAI 兼容接口时，
            // 预检按云端放行，识别也必须走云端，而不是落回本地引擎。
            state: OcrUiState {
                selected_engine: engine_id_of(settings.ocr_engine),
                cloud_configured: settings.cloud_ocr.configured,
                ..OcrUiState::default()
            },
            theme_mode: ThemeMode::System,
            commands,
            settings,
            before_install_hook,
            png: None,
            in_flight: None,
            missing_models: false,
            focus,
        }
    }

    /// 在途识别的取消标志（识别中为 `Some`）。
    pub fn in_flight_cancel(&self) -> Option<Arc<AtomicBool>> {
        self.in_flight.clone()
    }

    fn cancel_in_flight(&mut self) {
        if let Some(flag) = self.in_flight.take() {
            flag.store(true, Ordering::SeqCst);
        }
    }

    fn spawn_copy(&self, text: String, cx: &mut Context<Self>) {
        if let Some(commands) = self.commands.clone() {
            // 任务在独立线程上执行；这里只保证它被驱动到完成，结果无需处理
            let task = commands.copy_text(text);
            cx.spawn(async move |_this, _cx| {
                let _ = task.await;
            })
            .detach();
        }
    }

    fn start_recognition(
        &mut self,
        generation: u64,
        engine: OcrEngineId,
        language: OcrLanguage,
        cx: &mut Context<Self>,
    ) {
        self.cancel_in_flight();
        // 取消标志属于「识别作业」本身：无运行时句柄（测试/预览）时同样创建，
        // 这样所有关闭路径的行为与真实运行时一致。
        let cancel = Arc::new(AtomicBool::new(false));
        self.in_flight = Some(Arc::clone(&cancel));
        let (Some(commands), Some(png)) = (self.commands.clone(), self.png.clone()) else {
            return;
        };
        let task = commands.recognize_ocr_cancellable(
            generation,
            png,
            self.settings.ocr_mode,
            engine,
            language,
            cancel,
        );
        cx.spawn(async move |this, cx| {
            let result = match task.await {
                Ok(result) => result,
                Err(err) => failed_result(generation, engine, err.to_string()),
            };
            let _ = this.update(cx, |view, cx| {
                view.dispatch(OcrUiEvent::RecognitionCompleted(result), cx);
            });
        })
        .detach();
    }

    /// 运行 reducer 产生的一条副作用。
    fn run_effect(&mut self, effect: OcrUiEffect, cx: &mut Context<Self>) {
        match effect {
            OcrUiEffect::StartRecognition {
                generation,
                engine,
                language,
                ..
            } => self.start_recognition(generation, engine, language, cx),
            OcrUiEffect::CancelJob { .. } => self.cancel_in_flight(),
            OcrUiEffect::WriteClipboard(text) => self.spawn_copy(text, cx),
        }
    }

    fn apply(&mut self, event: OcrUiEvent, cx: &mut Context<Self>) -> Vec<OcrUiEffect> {
        let effects = reduce_ocr_ui(&mut self.state, event);
        for effect in effects.clone() {
            self.run_effect(effect, cx);
        }
        cx.notify();
        effects
    }

    /// 该事件是否开启新一轮识别（缺模型提示随之清除）。
    fn starts_new_recognition(event: &OcrUiEvent) -> bool {
        matches!(
            event,
            OcrUiEvent::OpenForImage { .. }
                | OcrUiEvent::SelectEngine(_)
                | OcrUiEvent::SelectLanguage(_)
        )
    }

    /// 把一个事件交给 reducer 并运行其副作用。
    pub fn dispatch(&mut self, event: OcrUiEvent, cx: &mut Context<Self>) -> Vec<OcrUiEffect> {
        match &event {
            // 在错误被格式化成文案之前，按类型记录「缺模型」
            OcrUiEvent::RecognitionCompleted(result) => {
                self.missing_models = matches!(result.error, Some(OcrError::ModelNotInstalled));
            }
            // 新一轮识别开始：错误随之清除
            event if Self::starts_new_recognition(event) => self.missing_models = false,
            _ => {}
        }
        self.apply(event, cx)
    }

    /// 当前聚焦控件的名称（`engine-Local` / `language-en` / `copy` / `close` / `root` …）。
    pub fn focused_control_id(&self, window: &Window, cx: &App) -> Option<&'static str> {
        self.focus.focused_id(window.focused(cx).as_ref())
    }

    /// 让根视图获得键盘焦点（Esc 与 Tab 从这里开始）。开窗后由调用方调用。
    pub fn focus_root(&mut self, window: &mut Window) {
        window.focus(&self.focus.root);
    }

    /// 截图流程交接：保存选区 PNG 并开始识别（`settings.ocr_mode` + 当前所选引擎/语言）。
    /// 片段 id 由时间生成；调用方持有真实 `ClipItem` 时改用
    /// [`Self::start_for_screenshot_with_id`]。
    pub fn start_for_screenshot(&mut self, png: Vec<u8>, cx: &mut Context<Self>) {
        let item_id = fresh_id();
        self.start_for_screenshot_with_id(png, item_id, cx);
    }

    /// [`Self::start_for_screenshot`] 的带真实片段 id 的形式。
    pub fn start_for_screenshot_with_id(
        &mut self,
        png: Vec<u8>,
        item_id: String,
        cx: &mut Context<Self>,
    ) {
        self.png = Some(png);
        self.dispatch(OcrUiEvent::OpenForImage { item_id }, cx);
    }

    /// 截图流程在抓屏/裁剪失败时调用：取消在途识别并在结果窗内直接显示错误。
    pub fn show_error(&mut self, message: String, cx: &mut Context<Self>) {
        self.cancel_in_flight();
        // 截图/裁剪失败永远不是缺模型错误
        self.missing_models = false;
        // 世代前移：此前在途任务即使忽略取消标志，其结果也会被门控丢弃
        self.state.generation = self.state.generation.saturating_add(1);
        self.state.recognizing = false;
        self.state.error = Some(message);
        cx.notify();
    }

    /// 所有关闭路径的共同前置：置位在途取消标志并让 reducer 记下窗口已关闭。
    fn prepare_to_close(&mut self, cx: &mut Context<Self>) {
        self.apply(OcrUiEvent::CloseWindow, cx);
    }

    /// 处理用户动作（按钮、引擎/语言选择）。
    pub fn handle_action(
        &mut self,
        action: OcrResultAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            OcrResultAction::Copy => {
                let text = self.state.text.clone();
                if !text.is_empty() {
                    self.spawn_copy(text, cx);
                }
            }
            OcrResultAction::Close => {
                self.prepare_to_close(cx);
                window.remove_window();
            }
            OcrResultAction::OpenSettings => {
                let commands = self.commands.clone();
                let hook = self.before_install_hook.clone();
                crate::app::open_settings_window_at(
                    cx,
                    commands,
                    hook,
                    crate::windows::settings::SettingsSection::Ocr,
                );
            }
            OcrResultAction::SelectEngine(engine) => {
                // 未接线引擎不进入 reducer：不发起识别，只提示
                if let Some(message) = unwired_engine_error(engine, self.is_zh()) {
                    // 与显式取消相同：置位取消标志并前移世代，在途任务迟到的结果
                    // 会被 reducer 的世代门控丢弃，不会覆盖提示或写入剪贴板。
                    self.cancel_in_flight();
                    self.missing_models = false;
                    self.state.recognizing = false;
                    self.state.generation = self.state.generation.saturating_add(1);
                    self.state.error = Some(message);
                    cx.notify();
                    return;
                }
                // UI 路径与 `dispatch` 一致：选择已接线引擎即开始新一轮识别，
                // 因此先清除缺模型标记
                self.missing_models = false;
                self.apply(OcrUiEvent::SelectEngine(engine), cx);
            }
            OcrResultAction::SelectLanguage(language) => {
                self.missing_models = false;
                self.apply(OcrUiEvent::SelectLanguage(language), cx);
            }
        }
    }

    fn is_zh(&self) -> bool {
        matches!(self.settings.language, Language::System | Language::ZhCn)
    }

    fn strings(&self) -> OcrResultStrings {
        ocr_result_strings(self.is_zh())
    }
}

impl Focusable for OcrResultWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.root.clone()
    }
}

#[allow(clippy::too_many_arguments)]
fn render_title_row(
    state: &OcrUiState,
    strings: OcrResultStrings,
    theme: ThemeTokens,
    enabled: &[OcrEngineId],
    zh: bool,
    focus: &OcrResultFocusHandles,
    focused: Option<FocusHandle>,
    first_tab_index: usize,
    on_engine: EngineSelectCallback,
    on_language: LanguageSelectCallback,
) -> impl IntoElement {
    div()
        .id("ocr-result-title-row")
        .debug_selector(|| "ocr-result-title-row".into())
        .flex_none()
        .w_full()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(10.))
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text_1)
                .child(strings.title),
        )
        .child(div().flex_1().child(render_engine_select(
            state.selected_engine,
            state.cloud_configured,
            theme,
            enabled,
            zh,
            &focus.engine,
            focused.clone(),
            first_tab_index,
            on_engine,
        )))
        .child(render_language_select_with(
            state.selected_language,
            theme,
            Some(&focus.language),
            focused,
            // 引擎句柄数组与 `enabled` 等长时，Tab 序号才连续
            first_tab_index + enabled.len(),
            on_language,
        ))
}

impl Render for OcrResultWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let system_dark = matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        let theme = self.theme_mode.resolve(system_dark);
        let strings = self.strings();
        let focused = window.focused(cx);
        let focus = self.focus.clone();

        let on_panel = Rc::new(cx.processor(|view: &mut Self, action, window, cx| {
            let action = match action {
                OcrResultPanelAction::Copy => OcrResultAction::Copy,
                OcrResultPanelAction::Close => OcrResultAction::Close,
                OcrResultPanelAction::OpenSettings => OcrResultAction::OpenSettings,
            };
            view.handle_action(action, window, cx)
        }));
        let on_engine = Rc::new(cx.processor(|view: &mut Self, engine, window, cx| {
            view.handle_action(OcrResultAction::SelectEngine(engine), window, cx)
        }));
        let on_language = Rc::new(cx.processor(|view: &mut Self, language, window, cx| {
            view.handle_action(OcrResultAction::SelectLanguage(language), window, cx)
        }));
        // Tab 顺序（根视图占 0）：引擎（已接线）→ 语言 → 操作栏
        let first_action_tab = 1 + WIRED_ENGINES.len() + OcrLanguage::ALL.len();

        div()
            .id("ocr-result-root")
            .debug_selector(|| "ocr-result-root".into())
            .size_full()
            .track_focus(&focus.root)
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                let key = event.keystroke.key.as_str();
                if key == "escape" {
                    cx.stop_propagation();
                    view.handle_action(OcrResultAction::Close, window, cx);
                } else if key == "tab" {
                    // gpui 不自带 Tab 键分发：在根视图按渲染时的 Tab 焦点顺序移动焦点
                    // （子控件的按键事件冒泡到这里，因此焦点在哪都能继续前进/后退）
                    cx.stop_propagation();
                    if event.keystroke.modifiers.shift {
                        window.focus_prev();
                    } else {
                        window.focus_next();
                    }
                }
            }))
            .bg(theme.bg_app)
            .font_family(ui_font_family())
            .p(px(12.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(render_title_row(
                &self.state,
                strings,
                theme,
                WIRED_ENGINES,
                self.is_zh(),
                &focus,
                focused.clone(),
                1,
                on_engine,
                on_language,
            ))
            .child(render_token_layer(
                &self.state.words,
                self.state.token_geometry_valid,
                theme,
            ))
            .child(render_result_panel(
                &self.state,
                strings,
                theme,
                self.missing_models,
                &focus,
                focused,
                first_action_tab,
                on_panel,
            ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_engine_and_language_changes_clear_missing_models() {
        // UI 路径与 `dispatch` 使用同一判定：选择引擎/语言即开始新一轮识别。
        let events = [
            OcrUiEvent::SelectEngine(OcrEngineId::Local),
            OcrUiEvent::SelectLanguage(OcrLanguage::En),
            OcrUiEvent::OpenForImage {
                item_id: "shot".into(),
            },
        ];
        for event in events {
            assert!(
                OcrResultWindow::starts_new_recognition(&event),
                "事件应开启新一轮识别：{event:?}"
            );
        }
        assert!(!OcrResultWindow::starts_new_recognition(
            &OcrUiEvent::CloseWindow
        ));
    }

    #[test]
    fn only_unwired_engines_report_not_available() {
        // 本地引擎与 OpenAI 兼容引擎均已接线：交给 reducer 正常识别
        assert_eq!(unwired_engine_error(OcrEngineId::Local, true), None);
        assert_eq!(unwired_engine_error(OcrEngineId::Openai, false), None);
        for engine in [OcrEngineId::Manga] {
            let zh = unwired_engine_error(engine, true).expect("应提示未接入");
            assert!(zh.contains("暂未接入"), "{zh}");
            let en = unwired_engine_error(engine, false).expect("应提示未接入");
            assert!(en.contains("not available"), "{en}");
        }
    }
}
