//! GPUI 内容查看器窗口壳（840×620，按 ID 加载正文/图片，支持真实位图缩放、平移、旋转与复制回剪贴板）。

use std::sync::Arc;

use gpui::{
    div, prelude::*, px, Context, FocusHandle, Focusable, FontWeight, IntoElement, KeyDownEvent,
    MouseButton, Render, RenderImage, Window,
};
use ipaste_core::model::{Language, OcrEngine, PasteRequest};

use crate::assets::icon;
use crate::i18n::strings_for;
use crate::image_util::{
    clamp_pan_offset, compute_stage_image_size, load_image_bgra, resolve_image_file_path,
    rotate_viewer_image,
};
use crate::services::AppCommands;
use crate::theme::{ui_font_family, ThemeMode, CONTROL_RADIUS};
use crate::viewer_state::{reduce_viewer, ViewerEffect, ViewerEvent, ViewerState};
use crate::views::main_panel::toast::{render_error_banner, render_toast};
use crate::views::viewer::image_stage::{render_image_stage, ImageStageAction, ImageStageModel};
use crate::views::viewer::ocr_slot::render_ocr_slot;
use crate::views::viewer::text_editor::render_text_editor;
use crate::views::viewer::toolbar::{render_viewer_toolbar, ViewerToolbarAction};
use crate::windows::ocr_result::OcrResultWindow;
use crate::{TextInputEvent, TextInputWindow};

pub struct ClipViewerWindow {
    pub state: ViewerState,
    preparing_ocr: bool,
    ocr_window: Option<gpui::WindowHandle<OcrResultWindow>>,
    pub language: Language,
    pub theme_mode: ThemeMode,
    pub render_image: Option<Arc<RenderImage>>,
    pub rendered_size: Option<(u32, u32)>,
    pub image_loading: bool,
    pub image_error: Option<String>,
    pub pan_offset: (f32, f32),
    commands: Option<AppCommands>,
    pub editor: gpui::Entity<TextInputWindow>,
    _editor_subscription: gpui::Subscription,
    focus_handle: FocusHandle,
    // One load, rotation or OCR preparation owns the current frame at a time.
    // Dropping the handle cancels pending work on replacement or close.
    image_task: Option<gpui::Task<()>>,
    image_render_gen: u64,
    stage_size_px: (f32, f32),
    drag_origin: Option<(f32, f32, f32, f32)>,
    toast: Option<String>,
}

impl ClipViewerWindow {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::new_with_commands(None, window, cx)
    }

    pub fn new_with_commands(
        commands: Option<AppCommands>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.on_release(|view, cx| {
            if let Some(image) = view.render_image.take() {
                cx.drop_image(image, None);
            }
        })
        .detach();
        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle);
        let editor = cx.new(|cx| {
            let mut input = TextInputWindow::new_embedded(window, cx);
            input.set_multiline(true);
            input.set_min_lines(6);
            input
        });
        let subscription = cx.subscribe_in(
            &editor,
            window,
            |view, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed(text)
                    if view
                        .state
                        .loaded_item
                        .as_ref()
                        .is_some_and(|i| i.clip_type != "image") =>
                {
                    view.dispatch(ViewerEvent::DraftEdited(text.clone()), cx);
                }
                TextInputEvent::EscapePressed if view.request_close(cx) => {
                    window.remove_window();
                }
                _ => {}
            },
        );
        let view = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            view.upgrade()
                .is_none_or(|view| view.update(cx, |v, cx| v.request_close(cx)))
        });
        if let Some(commands) = &commands {
            let settings = commands.settings();
            cx.spawn(async move |this, cx| {
                if let Ok(settings) = settings.await {
                    let _ = this.update(cx, |view, cx| {
                        view.language = settings.language;
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        Self {
            editor,
            _editor_subscription: subscription,
            state: ViewerState::default(),
            preparing_ocr: false,
            ocr_window: None,
            language: Language::ZhCn,
            theme_mode: ThemeMode::System,
            render_image: None,
            rendered_size: None,
            image_loading: false,
            image_error: None,
            pan_offset: (0.0, 0.0),
            commands,
            focus_handle,
            image_task: None,
            image_render_gen: 0,
            stage_size_px: (800.0, 460.0),
            drag_origin: None,
            toast: None,
        }
    }

    fn request_close(&mut self, cx: &mut Context<Self>) -> bool {
        self.dispatch(ViewerEvent::RequestClose, cx)
            .contains(&ViewerEffect::CloseWindow)
    }

    pub fn dispatch(&mut self, event: ViewerEvent, cx: &mut Context<Self>) -> Vec<ViewerEffect> {
        let is_open = matches!(&event, ViewerEvent::Open(_));
        let loaded_req = match &event {
            ViewerEvent::ItemLoaded { request_id, .. }
                if self.state.loading && self.state.window_open =>
            {
                Some(*request_id)
            }
            _ => None,
        };
        let is_rotate = matches!(&event, ViewerEvent::RotateClockwise);
        if is_rotate && (self.image_loading || self.render_image.is_none()) {
            return Vec::new();
        }
        let is_reset_zoom = matches!(&event, ViewerEvent::ResetZoom);
        let is_zoom_change = matches!(&event, ViewerEvent::ZoomIn | ViewerEvent::ZoomOut);

        let effects = reduce_viewer(&mut self.state, event);

        if is_open || effects.contains(&ViewerEffect::CloseWindow) {
            self.reset_image_cache(cx);
            self.toast = None;
        }
        if let Some(req_id) = loaded_req {
            if self.state.active_handoff.as_ref().map(|h| h.request_id) == Some(req_id) {
                let image_path = self
                    .state
                    .loaded_item
                    .as_ref()
                    .filter(|item| item.clip_type == "image")
                    .map(|item| item.text.clone());
                if let Some(path) = image_path {
                    self.start_load_image(req_id, path, cx);
                } else {
                    self.reset_image_cache(cx);
                    self.editor
                        .update(cx, |input, cx| input.set_text(&self.state.draft_text, cx));
                }
            }
        }
        if is_rotate {
            self.rebuild_rotated_image(cx);
        }
        if is_reset_zoom || (is_zoom_change && self.state.zoom_percent <= 100) {
            self.pan_offset = (0.0, 0.0);
            self.drag_origin = None;
        } else if is_zoom_change {
            self.clamp_pan();
        }

        cx.notify();
        effects
    }

    fn can_recognize(&self) -> bool {
        self.state.window_open
            && !self.state.loading
            && !self.preparing_ocr
            && !self.image_loading
            && self.image_error.is_none()
            && self.commands.is_some()
            && self.render_image.is_some()
            && self
                .state
                .loaded_item
                .as_ref()
                .is_some_and(|item| item.clip_type == "image")
    }

    fn recognize_image(&mut self, engine: OcrEngine, cx: &mut Context<Self>) {
        if !self.can_recognize() || (engine == OcrEngine::Local && !cfg!(windows)) {
            return;
        }
        let (Some(commands), Some(frame), Some(item)) = (
            self.commands.clone(),
            self.render_image.clone(),
            self.state.loaded_item.as_ref(),
        ) else {
            return;
        };
        self.state.error = None;
        self.toast = None;
        if let Some(handle) = self.ocr_window {
            if handle
                .update(cx, |view, window, cx| {
                    if view.state.selected_engine
                        != crate::windows::ocr_result::engine_id_of(engine)
                    {
                        return false;
                    }
                    if view.state.error.is_some() && !view.state.recognizing {
                        view.dispatch(
                            crate::ocr_state::OcrUiEvent::OpenForImage {
                                item_id: item.id.clone(),
                            },
                            cx,
                        );
                    }
                    window.activate_window();
                    true
                })
                .unwrap_or(false)
            {
                cx.notify();
                return;
            }
        }
        let generation = self.image_render_gen;
        let item_id = item.id.clone();
        self.preparing_ocr = true;
        let settings = commands.viewer_ocr_settings();
        let prepare = cx.background_executor().spawn(async move {
            let (settings, language) = settings.await.map_err(|e| e.to_string())?;
            let zh = matches!(settings.language, Language::ZhCn | Language::System);
            if engine == OcrEngine::Openai && !settings.cloud_ocr.configured {
                return Err(if zh {
                    "请先在设置中配置云端 OCR"
                } else {
                    "Configure cloud OCR in Settings first."
                }
                .to_string());
            }
            let png = crate::image_util::viewer_ocr_png(&frame)?;
            Ok((settings, language, png, zh))
        });
        self.image_task = Some(cx.spawn(async move |this, cx| {
            let prepared = prepare.await;
            let _ = this.update(cx, |view, cx| {
                if view.image_render_gen != generation || !view.state.window_open {
                    return;
                }
                view.preparing_ocr = false;
                cx.notify();
                let (mut settings, language, png, zh) = match prepared {
                    Ok(result) => result,
                    Err(e) => {
                        view.state.error = Some(e);
                        return;
                    }
                };
                // This selection applies only to the requested image, never to global preferences.
                settings.ocr_engine = engine;
                let opened = crate::app::open_ocr_result_window(cx, commands, settings, None)
                    .filter(|handle| {
                        handle
                            .update(cx, |result, _, cx| {
                                result.start_for_viewer(png, item_id, language, cx);
                            })
                            .is_ok()
                    });
                if opened.is_none() {
                    view.state.error = Some(
                        if zh {
                            "无法打开识别结果"
                        } else {
                            "Could not open OCR results."
                        }
                        .into(),
                    );
                }
                view.ocr_window = opened;
            });
        }));
        cx.notify();
    }

    pub fn copy_current_item(&mut self, cx: &mut Context<Self>) {
        let Some(item) = self.state.loaded_item.clone() else {
            return;
        };
        let Some(cmds) = self.commands.clone() else {
            self.toast = Some("当前预览未连接剪贴板服务".to_string());
            cx.notify();
            return;
        };
        let req = PasteRequest {
            history_id: item.id,
            clip_type: item.clip_type,
            text: if self.state.is_dirty {
                self.state.draft_text.clone()
            } else {
                item.text
            },
        };
        let task = cmds.copy_clip_only(req);
        cx.spawn(async move |this, cx| {
            let res = task.await;
            let _ = this.update(cx, |view, cx| {
                match res {
                    Ok(_) => {
                        view.toast = Some("已复制到剪贴板".to_string());
                    }
                    Err(err) => {
                        view.state.error = Some(err.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_current_draft(&mut self, cx: &mut Context<Self>) {
        let Some(cmds) = self.commands.clone() else {
            return;
        };
        if self.editor.read(cx).is_composing() {
            return;
        }
        let effects = self.dispatch(ViewerEvent::SaveRequested, cx);
        for effect in effects {
            if let ViewerEffect::SaveDraft {
                item_id,
                collection,
                text,
                request_id,
            } = effect
            {
                let task = cmds.update_clip_content(item_id, collection, text);
                cx.spawn(async move |this, cx| {
                    let res = task.await;
                    let _ = this.update(cx, |view, cx| {
                        view.dispatch(
                            ViewerEvent::SaveCompleted {
                                request_id,
                                result: res,
                            },
                            cx,
                        );
                    });
                })
                .detach();
            }
        }
    }

    fn replace_render_image(&mut self, image: Option<Arc<RenderImage>>, cx: &mut Context<Self>) {
        if let Some(previous) = std::mem::replace(&mut self.render_image, image) {
            // 在窗口更新结束后释放，此时当前窗口也已经归还给 App。
            cx.defer(move |cx| cx.drop_image(previous, None));
        }
    }

    fn reset_image_cache(&mut self, cx: &mut Context<Self>) {
        self.image_render_gen = self.image_render_gen.wrapping_add(1);
        self.preparing_ocr = false;
        self.ocr_window = None;
        self.image_task = None;
        self.replace_render_image(None, cx);
        self.rendered_size = None;
        self.image_loading = false;
        self.image_error = None;
        self.pan_offset = (0.0, 0.0);
        self.drag_origin = None;
    }

    fn start_load_image(&mut self, req_id: u64, raw_path: String, cx: &mut Context<Self>) {
        let Some(path) = resolve_image_file_path(&raw_path) else {
            self.reset_image_cache(cx);
            self.image_error = Some("缺少图片文件路径".to_string());
            return;
        };
        self.image_render_gen = self.image_render_gen.wrapping_add(1);
        let render_gen = self.image_render_gen;
        let angle = self.state.rotation_degrees;
        self.image_task = None;
        self.replace_render_image(None, cx);
        self.rendered_size = None;
        self.image_loading = true;
        self.image_error = None;
        self.pan_offset = (0.0, 0.0);
        self.drag_origin = None;

        let load_task = cx
            .background_executor()
            .spawn(async move { load_image_bgra(&path)?.into_render_image(angle) });

        self.image_task = Some(cx.spawn(async move |this, cx| {
            let outcome = load_task.await;
            let _ = this.update(cx, |view, cx| {
                if view.state.active_handoff.as_ref().map(|h| h.request_id) != Some(req_id)
                    || view.image_render_gen != render_gen
                {
                    return;
                }
                view.image_loading = false;
                match outcome {
                    Ok((w, h, render_img)) => {
                        view.rendered_size = Some((w, h));
                        view.replace_render_image(Some(render_img), cx);
                        view.image_error = None;
                        view.clamp_pan();
                    }
                    Err(err) => {
                        view.rendered_size = None;
                        view.replace_render_image(None, cx);
                        view.image_error = Some(err);
                    }
                }
                cx.notify();
            });
        }));
    }

    fn rebuild_rotated_image(&mut self, cx: &mut Context<Self>) {
        let Some(frame) = self.render_image.clone() else {
            return;
        };
        self.image_render_gen = self.image_render_gen.wrapping_add(1);
        let render_gen = self.image_render_gen;
        let previous_angle = (self.state.rotation_degrees + 270) % 360;
        self.preparing_ocr = false;
        self.ocr_window = None;
        self.image_loading = true;
        let task = cx
            .background_executor()
            .spawn(async move { rotate_viewer_image(&frame) });
        self.image_task = Some(cx.spawn(async move |this, cx| {
            let outcome = task.await;
            let _ = this.update(cx, |view, cx| {
                if view.image_render_gen != render_gen {
                    return;
                }
                view.image_loading = false;
                match outcome {
                    Ok((w, h, render_img)) => {
                        view.rendered_size = Some((w, h));
                        view.replace_render_image(Some(render_img), cx);
                        view.image_error = None;
                        view.clamp_pan();
                    }
                    Err(err) => {
                        view.state.rotation_degrees = previous_angle;
                        view.image_error = Some(err);
                    }
                }
                cx.notify();
            });
        }));
    }

    fn clamp_pan(&mut self) {
        let Some((iw, ih)) = self.rendered_size else {
            self.pan_offset = (0.0, 0.0);
            return;
        };
        let (stage_w, stage_h) = self.stage_size_px;
        let (draw_w, draw_h) =
            compute_stage_image_size(iw, ih, stage_w, stage_h, self.state.zoom_percent);
        self.pan_offset = clamp_pan_offset(
            self.pan_offset.0,
            self.pan_offset.1,
            draw_w,
            draw_h,
            stage_w,
            stage_h,
        );
    }

    fn handle_stage_action(&mut self, action: ImageStageAction, cx: &mut Context<Self>) {
        match action {
            ImageStageAction::ZoomIn => {
                self.dispatch(ViewerEvent::ZoomIn, cx);
            }
            ImageStageAction::ZoomOut => {
                self.dispatch(ViewerEvent::ZoomOut, cx);
            }
            ImageStageAction::ToggleZoom => {
                if self.state.zoom_percent > 100 {
                    self.dispatch(ViewerEvent::ResetZoom, cx);
                } else {
                    self.state.zoom_percent = 200;
                    self.pan_offset = (0.0, 0.0);
                    self.drag_origin = None;
                    cx.notify();
                }
            }
            ImageStageAction::DragStart { x, y } => {
                if self.state.zoom_percent > 100 {
                    self.drag_origin = Some((x, y, self.pan_offset.0, self.pan_offset.1));
                }
            }
            ImageStageAction::DragMove { x, y } => {
                if let Some((start_x, start_y, start_pan_x, start_pan_y)) = self.drag_origin {
                    self.pan_offset = (start_pan_x + (x - start_x), start_pan_y + (y - start_y));
                    self.clamp_pan();
                    cx.notify();
                }
            }
            ImageStageAction::DragEnd => {
                self.drag_origin = None;
            }
            ImageStageAction::StageResized { width, height } => {
                self.stage_size_px = (width, height);
                self.clamp_pan();
                cx.notify();
            }
        }
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let mods = &ev.keystroke.modifiers;
        let primary = mods.platform || mods.control;
        let key = ev.keystroke.key.as_str();
        let is_image = self
            .state
            .loaded_item
            .as_ref()
            .is_some_and(|i| i.clip_type == "image");

        let input = self.editor.read(cx);
        if input.focus_handle(cx).is_focused(window)
            && (input.is_composing()
                || key.eq_ignore_ascii_case("escape")
                || key.eq_ignore_ascii_case("esc")
                || (primary && key.eq_ignore_ascii_case("c") && input.has_selection()))
        {
            return;
        }
        if key.eq_ignore_ascii_case("escape") || key.eq_ignore_ascii_case("esc") {
            let effects = self.dispatch(ViewerEvent::RequestClose, cx);
            if effects.contains(&ViewerEffect::CloseWindow) {
                window.remove_window();
            }
            cx.stop_propagation();
            return;
        }
        if primary && !mods.alt && key.eq_ignore_ascii_case("c") {
            self.copy_current_item(cx);
            cx.stop_propagation();
            return;
        }
        if primary && !mods.alt && key.eq_ignore_ascii_case("s") && self.state.can_save() {
            self.save_current_draft(cx);
            cx.stop_propagation();
            return;
        }
        if is_image && !mods.alt {
            match key {
                "+" | "=" => {
                    self.dispatch(ViewerEvent::ZoomIn, cx);
                    cx.stop_propagation();
                }
                "-" | "_" => {
                    self.dispatch(ViewerEvent::ZoomOut, cx);
                    cx.stop_propagation();
                }
                "0" => {
                    self.dispatch(ViewerEvent::ResetZoom, cx);
                    cx.stop_propagation();
                }
                k if !primary && k.eq_ignore_ascii_case("o") => {
                    self.recognize_image(OcrEngine::Local, cx);
                    cx.stop_propagation();
                }
                k if !primary && k.eq_ignore_ascii_case("r") => {
                    self.dispatch(ViewerEvent::RotateClockwise, cx);
                    cx.stop_propagation();
                }
                _ => {}
            }
        }
    }
}

impl Focusable for ClipViewerWindow {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ClipViewerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let system_dark = matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        let theme = self.theme_mode.resolve(system_dark);
        let strings = strings_for(self.language);
        let zh = matches!(self.language, Language::System | Language::ZhCn);

        let is_image = self
            .state
            .loaded_item
            .as_ref()
            .is_some_and(|i| i.clip_type == "image");

        let viewer_entity = cx.entity().downgrade();
        let stage_entity = cx.entity().downgrade();
        let ocr_entity = cx.entity().downgrade();
        let drawn_image = self.image_render_gen;

        div()
            .size_full()
            .track_focus(&self.focus_handle)
            .font_family(ui_font_family())
            .bg(theme.bg_app)
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_key_down(cx.listener(Self::on_key_down))
            .child(render_viewer_toolbar(
                &self.state,
                self.language,
                strings,
                theme,
                move |action, window, cx| {
                    let _ = viewer_entity.update(cx, |view, cx| match action {
                        ViewerToolbarAction::ZoomOut => {
                            view.dispatch(ViewerEvent::ZoomOut, cx);
                        }
                        ViewerToolbarAction::ResetZoom => {
                            view.dispatch(ViewerEvent::ResetZoom, cx);
                        }
                        ViewerToolbarAction::ZoomIn => {
                            view.dispatch(ViewerEvent::ZoomIn, cx);
                        }
                        ViewerToolbarAction::RotateClockwise => {
                            view.dispatch(ViewerEvent::RotateClockwise, cx);
                        }
                        ViewerToolbarAction::Copy => {
                            view.copy_current_item(cx);
                        }
                        ViewerToolbarAction::Save => {
                            view.save_current_draft(cx);
                        }
                        ViewerToolbarAction::Close => {
                            let effects = view.dispatch(ViewerEvent::RequestClose, cx);
                            if effects.contains(&ViewerEffect::CloseWindow) {
                                window.remove_window();
                            }
                        }
                    });
                },
            ))
            .child(render_error_banner(self.state.error.as_deref(), theme))
            .when(self.state.close_confirm_open, |el| {
                el.child(
                    div()
                        .w_full()
                        .px(px(14.))
                        .py(px(9.))
                        .bg(theme.danger_bg)
                        .border_b_1()
                        .border_color(theme.danger_border)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(10.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .child(icon("alert-circle", 14.0, theme.danger))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.danger)
                                        .child(strings.viewer_unsaved_prompt),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .px(px(9.))
                                        .py(px(3.))
                                        .rounded(px(CONTROL_RADIUS))
                                        .cursor_pointer()
                                        .border_1()
                                        .border_color(theme.border_hairline)
                                        .bg(theme.surface)
                                        .text_size(px(11.5))
                                        .text_color(theme.text_1)
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _ev, _window, cx| {
                                                this.dispatch(ViewerEvent::CancelClosePrompt, cx);
                                            }),
                                        )
                                        .child(strings.viewer_cancel),
                                )
                                .child(
                                    div()
                                        .px(px(9.))
                                        .py(px(3.))
                                        .rounded(px(CONTROL_RADIUS))
                                        .cursor_pointer()
                                        .bg(theme.danger)
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(theme.on_danger)
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _ev, window, cx| {
                                                let effects = this.dispatch(
                                                    ViewerEvent::ConfirmDiscardAndClose,
                                                    cx,
                                                );
                                                if effects.contains(&ViewerEffect::CloseWindow) {
                                                    window.remove_window();
                                                }
                                            }),
                                        )
                                        .child(strings.viewer_discard),
                                ),
                        ),
                )
            })
            .child(if is_image {
                let path = self
                    .state
                    .loaded_item
                    .as_ref()
                    .map(|i| i.text.as_str())
                    .unwrap_or("");
                div()
                    .flex_1()
                    .min_h(px(0.))
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(render_image_stage(
                        ImageStageModel {
                            image_path: path,
                            render_image: self.render_image.as_ref(),
                            image_size: self.rendered_size,
                            loading: self.image_loading,
                            error: self.image_error.as_deref(),
                            stage_size_px: self.stage_size_px,
                            pan_offset: self.pan_offset,
                            zoom_percent: self.state.zoom_percent,
                            rotation_degrees: self.state.rotation_degrees,
                            zh,
                        },
                        theme,
                        move |action, _window, cx| {
                            let _ = stage_entity.update(cx, |view, cx| {
                                view.handle_stage_action(action, cx);
                            });
                        },
                    ))
                    .child(render_ocr_slot(
                        self.can_recognize(),
                        self.preparing_ocr,
                        zh,
                        theme,
                        move |engine, _, cx| {
                            let _ = ocr_entity.update(cx, |view, cx| {
                                if view.image_render_gen == drawn_image {
                                    view.recognize_image(engine, cx);
                                }
                            });
                        },
                    ))
                    .into_any_element()
            } else {
                self.editor.update(cx, |editor, _| editor.sync_theme(theme));
                let editable = self.commands.is_some() && self.state.loaded_item.is_some();
                let focused = self.editor.read(cx).focus_handle(cx).is_focused(window);
                render_text_editor(
                    &self.state.draft_text,
                    editable.then(|| self.editor.clone()),
                    focused,
                    theme,
                )
                .into_any_element()
            })
            .child(render_toast(self.toast.as_deref(), theme))
    }
}
