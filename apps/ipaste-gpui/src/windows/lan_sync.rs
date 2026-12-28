//! 跨设备同步窗口：定时读取同步状态并渲染，把用户操作转成同步命令。
//!
//! 事件由主线程泵统一消费（配对请求到达时它会打开本窗口），所以这里用轮询
//! 取状态：窗口关闭再打开也不会漏掉当前状态，代码也最简单。

use std::time::Duration;

use crate::services::AppCommands;
use crate::sync::SyncShared;
use crate::text_input::TextInputWindow;
use crate::views::lan_sync::view::{
    clear_focus_pool, focus_handles_used, render_lan_sync, set_focus_pool, JoinConfirmation,
    JoinInputs, LanAction, LanView,
};
use gpui::{div, prelude::*, Context, Entity, IntoElement, Render, Window};

impl JoinConfirmation {
    fn matches(&self, rendered: &str, selected: Option<&str>, pin: &str) -> bool {
        self.endpoint_id == rendered && selected == Some(rendered) && self.pin == pin
    }
}

#[cfg(test)]
#[test]
fn pairing_confirmation_is_bound_to_the_selected_device_and_unchanged_pin() {
    let confirmation = JoinConfirmation {
        endpoint_id: "device-a".into(),
        pin: "012345".into(),
        fingerprint: "demo".into(),
    };
    assert!(confirmation.matches("device-a", Some("device-a"), "012345"));
    assert!(!confirmation.matches("device-a", Some("device-b"), "012345"));
    assert!(!confirmation.matches("device-b", Some("device-a"), "012345"));
    assert!(!confirmation.matches("device-a", Some("device-a"), "012346"));
    assert!(!confirmation.matches("device-a", None, "012345"));
}

pub struct LanSyncWindow {
    commands: Option<AppCommands>,
    sync: Option<std::sync::Arc<SyncShared>>,
    pin_input: Entity<TextInputWindow>,
    ticket_input: Entity<TextInputWindow>,
    view: LanView,
    /// 一次刷新是否正在进行，避免定时器叠加发起重复读取。
    refreshing: bool,
    action_pending: bool,
    /// 第一次点「撤销」记下的设备。
    armed_revoke: Option<String>,
    /// 可点击元素的键盘焦点句柄。句柄必须跨帧保持不变，所以缓存复用。
    focus_handles: Vec<gpui::FocusHandle>,
}

impl LanSyncWindow {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_commands(None, window, cx)
    }

    pub fn with_commands(
        commands: Option<AppCommands>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let sync = commands.as_ref().and_then(|c| c.sync());
        let pin_input = cx.new(|cx| {
            let mut input = TextInputWindow::new_embedded(window, cx);
            input.set_placeholder("000000");
            input
        });
        let ticket_input = cx.new(|cx| {
            let mut input = TextInputWindow::new_embedded(window, cx);
            input.set_placeholder("ipaste-pair-v1:...");
            input
        });
        cx.spawn(async move |this, cx| loop {
            // 窗口关闭后 update 失败：借此退出，不留下一直空转的定时器。
            if this.update(cx, |win, cx| win.refresh(cx)).is_err() {
                break;
            }
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
        })
        .detach();
        Self {
            commands,
            sync,
            pin_input,
            ticket_input,
            view: LanView {
                state: Default::default(),
                zh: true,
                theme: crate::theme::ThemeMode::System,
                selected_nearby: None,
                input_error: None,
                confirm_revoke: None,
                confirm_join: None,
            },
            refreshing: false,
            action_pending: false,
            armed_revoke: None,
            focus_handles: Vec::new(),
        }
    }

    /// 读取一次同步状态。同步句柄在应用启动后才就绪，所以每次都重新取。
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refreshing {
            return;
        }
        let Some(commands) = self.commands.clone() else {
            return;
        };
        if self.sync.is_none() {
            self.sync = commands.sync();
        }
        self.refreshing = true;
        let task = commands.lan_state();
        cx.spawn(async move |this, cx| {
            let outcome = task.await;
            this.update(cx, |win, _cx| {
                win.refreshing = false;
                if let Ok(state) = outcome {
                    win.view.zh = state.zh;
                    win.view.state = state;
                    if let Some(sync) = &win.sync {
                        win.view.state.joining = sync.joining();
                    }
                }
                _cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn handle_action(&mut self, action: LanAction, window: &mut Window, cx: &mut Context<Self>) {
        let joining = matches!(action, LanAction::JoinTicket | LanAction::JoinNearby { .. });
        if self.action_pending || (joining && self.view.state.joining) {
            return;
        }
        let sync = self
            .sync
            .clone()
            .or_else(|| self.commands.as_ref().and_then(|c| c.sync()));
        let sync = sync.filter(|_| self.view.state.running);
        // 输入框内容在点击时读取：渲染时捕获的副本最长会晚 500ms。
        let pin = || self.pin_input.read(cx).text().trim().to_string();
        let ticket = || self.ticket_input.read(cx).text().trim().to_string();
        let t = |zh: &'static str, en: &'static str| if self.view.zh { zh } else { en };
        self.view.input_error = None;
        self.view.state.join_error = None;
        if let Some(sync) = &sync {
            sync.clear_join_error();
        }
        if !matches!(action, LanAction::Revoke(_)) {
            self.armed_revoke = None;
        }
        if sync.is_none() {
            self.view.input_error = Some(t("设备同步未启动", "Device sync is not running").into());
            cx.notify();
            return;
        }
        let result = match action {
            LanAction::CreateInvite => {
                self.view.state.join_error = None;
                sync.map(|s| s.create_invite())
            }
            LanAction::CancelInvite => sync.map(|s| s.cancel_invite()),
            LanAction::CopyTicket(text) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                None
            }
            LanAction::SelectNearby(id) => {
                self.view.selected_nearby = Some(id);
                self.view.confirm_join = None;
                None
            }
            LanAction::RequestJoinConfirm => {
                // 对端可能已从附近列表消失：只有它还在、指纹算得出来时才进入确认。
                let peer = self
                    .view
                    .selected_nearby
                    .as_ref()
                    .and_then(|id| self.view.state.nearby.iter().find(|p| &p.endpoint_id == id))
                    .cloned();
                let pin = pin();
                let valid = crate::views::lan_sync::view::valid_pin(&pin);
                match (
                    valid,
                    peer.and_then(|p| {
                        ipaste_sync::lan::fingerprint_of_endpoint(&p.endpoint_id)
                            .map(|f| (p.endpoint_id, f))
                    }),
                ) {
                    (true, Some((endpoint_id, fingerprint))) => {
                        self.view.confirm_join = Some(JoinConfirmation {
                            endpoint_id,
                            pin,
                            fingerprint,
                        });
                        None
                    }
                    (false, _) => {
                        self.view.input_error = Some(
                            t(
                                "请输入对方显示的 6 位数字",
                                "Enter the 6 digits shown on the other device",
                            )
                            .into(),
                        );
                        None
                    }
                    (true, None) => {
                        self.view.input_error = Some(
                            t(
                                "对方已不在附近设备里，请重新选择",
                                "That device is no longer nearby. Pick it again.",
                            )
                            .into(),
                        );
                        None
                    }
                }
            }
            LanAction::CancelJoin => {
                self.view.confirm_join = None;
                None
            }
            LanAction::JoinNearby { endpoint_id } => {
                let confirmed = self.view.confirm_join.take().filter(|c| {
                    c.matches(&endpoint_id, self.view.selected_nearby.as_deref(), &pin())
                });
                if let Some(confirmed) = confirmed {
                    sync.map(|s| s.join_nearby(confirmed.endpoint_id, confirmed.pin))
                } else {
                    self.view.input_error = Some(
                        t(
                            "设备或 PIN 已变化，请重新确认",
                            "Device or PIN changed. Confirm again.",
                        )
                        .into(),
                    );
                    None
                }
            }
            LanAction::JoinTicket => {
                let ticket = ticket();
                if ticket.is_empty() {
                    self.view.input_error = Some(
                        t(
                            "请先粘贴对方发来的邀请码",
                            "Paste the invite code you received first",
                        )
                        .into(),
                    );
                    None
                } else {
                    sync.map(|s| s.join_ticket(ticket))
                }
            }
            LanAction::RespondPair { request_id, accept } => {
                // 立即收起卡片，避免下一次轮询前还能再点一次。
                self.view.state.pending = None;
                sync.map(|s| s.respond_pair(request_id, accept))
            }
            LanAction::SetSendMode(node_id, mode) => {
                self.set_mode(&node_id, true, mode);
                sync.map(|s| s.set_send_mode(node_id, mode))
            }
            LanAction::SetRecvMode(node_id, mode) => {
                self.set_mode(&node_id, false, mode);
                sync.map(|s| s.set_recv_mode(node_id, mode))
            }
            LanAction::ToggleAutoPush => {
                if let Some(commands) = self.commands.clone() {
                    let task = commands.set_auto_push(!self.view.state.auto_push_on);
                    self.action_pending = true;
                    cx.spawn(async move |this, cx| {
                        let result = task.await;
                        let _ = this.update(cx, |win, cx| {
                            win.action_pending = false;
                            match result {
                                Ok(settings) => win.view.state.auto_push_on = settings.master,
                                Err(error) => win.view.input_error = Some(error.to_string()),
                            }
                            win.refresh(cx);
                            cx.notify();
                        });
                    })
                    .detach();
                }
                None
            }
            LanAction::Disconnect(node_id) => sync.map(|s| s.disconnect_device(node_id)),
            LanAction::Revoke(node_id) => {
                // 撤销后只能删除再重新配对：第一次点击只是确认，第二次才执行。
                // 点别的按钮会取消待确认状态。
                match self.armed_revoke.take() {
                    Some(armed) if armed == node_id => sync.map(|s| s.revoke_device(node_id)),
                    _ => {
                        self.armed_revoke = Some(node_id);
                        None
                    }
                }
            }
            LanAction::Delete(node_id) => sync.map(|s| s.delete_device(node_id)),
        };
        if let Some(task) = result {
            // Approval can take two minutes. Only block another join while waiting.
            if joining {
                self.view.state.joining = true;
            } else {
                self.action_pending = true;
            }
            cx.spawn(async move |this, cx| {
                let result = task.await;
                let _ = this.update(cx, |win, cx| {
                    if joining {
                        win.view.state.joining = win.sync.as_ref().is_some_and(|s| s.joining());
                        if result.is_ok() {
                            win.ticket_input
                                .update(cx, |input, cx| input.set_text("", cx));
                            win.pin_input.update(cx, |input, cx| input.set_text("", cx));
                            win.view.selected_nearby = None;
                        }
                    } else {
                        win.action_pending = false;
                    }
                    if let Err(error) = result {
                        win.view.input_error = Some(error.to_string());
                    }
                    win.refresh(cx);
                    cx.notify();
                });
            })
            .detach();
        }
        let _ = window;
        cx.notify();
    }

    fn set_mode(&mut self, node_id: &str, send: bool, mode: ipaste_core::model::AutoSyncMode) {
        // 同步更新本地快照：500ms 内连点另一个模式时，读到的是刚改过的值。
        if let Some(device) = self
            .view
            .state
            .devices
            .iter_mut()
            .find(|d| d.device.node_id == node_id)
            .map(|d| &mut d.device)
        {
            if send {
                device.auto_sync_mode = mode;
            } else {
                device.recv_auto_sync_mode = mode;
            }
        }
    }
}

impl Render for LanSyncWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let system_dark = matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        self.view.confirm_revoke = self.armed_revoke.clone();

        let entity = cx.entity().downgrade();
        let on_action = move |action: LanAction, window: &mut Window, cx: &mut gpui::App| {
            let _ = entity.update(cx, |win, cx| win.handle_action(action, window, cx));
        };
        let pin_input = self.pin_input.clone();
        let ticket_input = self.ticket_input.clone();

        // 键盘焦点：可点击元素的数量随设备数变化，按上一帧的用量准备，用完下次补。
        self.focus_handles.resize_with(64, || cx.focus_handle());
        set_focus_pool(self.focus_handles.clone());
        let rendered = div()
            .size_full()
            .id("lan-sync-scroll")
            .overflow_y_scroll()
            .child(render_lan_sync(
                &self.view,
                system_dark,
                JoinInputs {
                    pin: div().child(pin_input).into_any_element(),
                    ticket: div().child(ticket_input).into_any_element(),
                },
                &on_action,
            ));
        let used = focus_handles_used();
        clear_focus_pool();
        if used >= self.focus_handles.len() {
            self.focus_handles
                .resize_with(used + 16, || cx.focus_handle());
        }
        rendered
    }
}
