//! Manual sending always needs an explicit recipient and confirmation.
use gpui::{
    div, prelude::*, px, size, App, Bounds, Context, FocusHandle, FontWeight, KeyDownEvent,
    MouseButton, Render, ScrollHandle, TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use ipaste_core::model::DeviceOnline;
use ipaste_sync::lan::registry::ManualClip;

use crate::services::AppCommands;
use crate::theme::{ui_font_family, ThemeMode};

pub(crate) fn open(
    cx: &mut App,
    commands: AppCommands,
    item: ManualClip,
    preview: String,
    zh: bool,
) -> bool {
    let bounds = Bounds::centered(None, size(px(430.), px(390.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(
                if zh {
                    "发送至设备"
                } else {
                    "Send to device"
                }
                .into(),
            ),
            ..Default::default()
        }),
        focus: true,
        show: true,
        ..Default::default()
    };
    cx.open_window(options, |window, cx| {
        cx.new(|cx| {
            let focus = cx.focus_handle();
            window.focus(&focus);
            let mut picker = SendWindow {
                commands,
                item,
                preview,
                zh,
                focus,
                devices: Vec::new(),
                selected: None,
                notice: None,
                scroll: ScrollHandle::default(),
                phase: Phase::Idle,
            };
            picker.refresh(cx);
            picker
        })
    })
    .is_ok()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    Loading,
    Sending,
    Queued,
}

pub struct SendWindow {
    commands: AppCommands,
    item: ManualClip,
    preview: String,
    zh: bool,
    focus: FocusHandle,
    scroll: ScrollHandle,
    devices: Vec<(String, String)>,
    selected: Option<usize>,
    notice: Option<String>,
    phase: Phase,
}

impl SendWindow {
    fn text(&self, zh: &'static str, en: &'static str) -> &'static str {
        if self.zh {
            zh
        } else {
            en
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.phase != Phase::Idle {
            return;
        }
        self.phase = Phase::Loading;
        self.devices.clear();
        self.selected = None;
        self.notice = None;
        let task = self.commands.lan_state();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |view, cx| {
                view.phase = Phase::Idle;
                match result {
                    Ok(state) if state.running => {
                        view.devices = state
                            .devices
                            .into_iter()
                            .filter(|info| {
                                info.online == DeviceOnline::Connected
                                    && info.device.revoked_at.is_none()
                            })
                            .map(|info| (info.device.node_id, info.device.device_name))
                            .collect();
                    }
                    Ok(_) => {
                        view.notice = Some(
                            view.text("设备同步未启动", "Device sync is not running.")
                                .into(),
                        )
                    }
                    Err(error) => view.notice = Some(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn select(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.phase == Phase::Idle && index < self.devices.len() {
            self.selected = Some(index);
            self.scroll.scroll_to_item(index);
            self.notice = None;
            cx.notify();
        }
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if self.phase != Phase::Idle {
            return;
        }
        let Some((id, name)) = self.selected.and_then(|i| self.devices.get(i)).cloned() else {
            return;
        };
        let Some(sync) = self.commands.sync() else {
            return;
        };
        self.phase = Phase::Sending;
        let job = sync.send_item(id, self.item.clone());
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(()) => {
                        view.phase = Phase::Queued;
                        view.notice = Some(if view.zh {
                            format!("已加入「{name}」的发送队列")
                        } else {
                            format!("Queued for {name}")
                        });
                    }
                    Err(error) => {
                        view.phase = Phase::Idle;
                        view.selected = None;
                        view.notice = Some(error.to_string());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev.keystroke.key.as_str() {
            "escape" => window.remove_window(),
            "enter" if self.phase == Phase::Queued => window.remove_window(),
            "enter" if !ev.is_held => self.confirm(cx),
            "up" => self.select(self.selected.unwrap_or(1).saturating_sub(1), cx),
            "down" => self.select(self.selected.map_or(0, |i| i + 1), cx),
            "r" => self.refresh(cx),
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Render for SendWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = ThemeMode::System.resolve(matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        ));
        let ready = self.phase == Phase::Idle;
        let can_send = ready && self.selected.is_some();
        let rows = self
            .devices
            .iter()
            .enumerate()
            .map(|(i, (id, name))| {
                let chosen = self.selected == Some(i);
                let token = id.chars().take(8).collect::<String>();
                let id = id.clone();
                div()
                    .w_full()
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(40.))
                    .px(px(10.))
                    .border_1()
                    .rounded(px(7.))
                    .border_color(if chosen {
                        theme.border_accent
                    } else {
                        theme.border_hairline
                    })
                    .bg(if chosen {
                        theme.accent_soft
                    } else {
                        theme.surface
                    })
                    .when(ready, |row| {
                        row.cursor_pointer()
                            .hover(|s| s.bg(theme.surface_hover))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |view, _, _, cx| {
                                    if view.devices.get(i).is_some_and(|(node, _)| *node == id) {
                                        view.select(i, cx);
                                    }
                                }),
                            )
                    })
                    .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                    .child(
                        div()
                            .text_color(theme.text_3)
                            .text_size(px(11.))
                            .child(token),
                    )
            })
            .collect::<Vec<_>>();
        let message = match self.phase {
            Phase::Loading => self.text("正在查询在线设备…", "Checking online devices…"),
            Phase::Sending => self.text("正在加入队列…", "Queuing…"),
            _ if self.notice.is_some() => self.notice.as_deref().unwrap_or_default(),
            _ if self.devices.is_empty() => self.text(
                "没有在线的已配对设备，请先在设备同步中配对。",
                "No paired device is online. Pair in Device Sync first.",
            ),
            _ => self.text(
                "↑ ↓ 选择设备，Enter 发送，R 刷新",
                "↑ ↓ Select · Enter to send · R to refresh",
            ),
        };
        let button = || {
            div()
                .h(px(30.))
                .px(px(12.))
                .flex()
                .items_center()
                .rounded(px(6.))
                .bg(theme.surface_inset)
        };
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .font_family(ui_font_family())
            .text_size(px(13.))
            .text_color(theme.text_1)
            .bg(theme.bg_app)
            .flex()
            .flex_col()
            .p(px(16.))
            .gap(px(10.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(if self.item.category_id.is_some() {
                        self.text("发送分类快照", "Send saved copy")
                    } else {
                        self.text("发送历史片段", "Send history item")
                    }),
            )
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_color(theme.text_2)
                    .child(self.preview.clone()),
            )
            .child(
                div()
                    .id("send-devices")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .children(rows),
            )
            .child(
                div()
                    .debug_selector(|| "send-status".into())
                    .text_size(px(12.))
                    .text_color(theme.text_2)
                    .child(message.to_owned()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when(ready, |bar| {
                        bar.child(
                            button()
                                .cursor_pointer()
                                .child(self.text("刷新", "Refresh"))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|view, _, _, cx| view.refresh(cx)),
                                ),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        button()
                            .cursor_pointer()
                            .child(self.text("关闭", "Close"))
                            .on_mouse_down(MouseButton::Left, |_, w, _| w.remove_window()),
                    )
                    .when(ready, |bar| {
                        bar.child(
                            button()
                                .debug_selector(|| "send-confirm".into())
                                .text_color(theme.text_faint)
                                .child(self.text("发送", "Send"))
                                .when(can_send, |el| {
                                    el.bg(theme.accent_fill)
                                        .text_color(theme.on_accent_fill)
                                        .cursor_pointer()
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|view, _, _, cx| view.confirm(cx)),
                                        )
                                }),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::start_preview_context;
    use crate::windows::main_panel::MainPanelWindow;
    use gpui::{TestAppContext, VisualTestContext};

    fn wait_for(win: &mut VisualTestContext, mut ready: impl FnMut(&App) -> bool) {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(4);
        loop {
            win.run_until_parked();
            if win.read(&mut ready) {
                break;
            }
            assert!(std::time::Instant::now() < end);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[gpui::test]
    fn picker_requires_a_device_and_binds_the_original_snapshot(cx: &mut TestAppContext) {
        cx.update(crate::bind_keys);
        let dir = tempfile::tempdir().unwrap();
        let app = start_preview_context(dir.path().to_owned()).unwrap();
        let commands = app.commands();
        commands.seed_demo_if_empty().recv().unwrap();
        let (panel, win) =
            cx.add_window_view(|w, cx| MainPanelWindow::new(Some(commands.clone()), w, cx));
        wait_for(win, |a| !panel.read(a).state.loading);
        win.simulate_keystrokes("ctrl-2");
        wait_for(win, |a| !panel.read(a).state.category_items.is_empty());
        let snapshot = win.read(|a| panel.read(a).state.category_items[0].clone());
        win.simulate_keystrokes("ctrl-shift-s");
        let picker = win
            .read(|a| a.windows().iter().find_map(|h| h.downcast::<SendWindow>()))
            .expect("send picker");
        wait_for(win, |a| {
            picker.read(a).is_ok_and(|p| p.phase == Phase::Idle)
        });
        win.read(|a| {
            let view = picker.read(a).unwrap();
            assert_eq!(view.item.id, snapshot.id);
            assert_eq!(
                view.item.category_id.as_deref(),
                Some(snapshot.category_id.as_str())
            );
            assert!(view.notice.is_some() && view.devices.is_empty());
        });
        win.update(|_, cx| {
            picker
                .update(cx, |view, _, cx| {
                    view.devices = vec![("test-node".into(), "Test".into())];
                    view.confirm(cx);
                    assert!(view.phase == Phase::Idle);
                    view.select(0, cx);
                    view.confirm(cx);
                    assert!(view.phase == Phase::Sending);
                })
                .unwrap()
        });
        wait_for(win, |a| {
            picker.read(a).is_ok_and(|p| p.phase == Phase::Idle)
        });
        win.read(|a| {
            let view = picker.read(a).unwrap();
            assert!(view.notice.is_some() && view.selected.is_none());
        });
    }
}
