//! 跨设备局域网同步独立窗口壳（配对状态、附近设备、已配对信任表与高优先级审批队列）。

use gpui::{div, prelude::*, px, Context, IntoElement, Render, Window};
use ipaste_core::model::AutoSyncMode;
use ipaste_sync::lan::discovery::NearbyPeerSnapshot;
use ipaste_sync::lan::service::{LanDeviceView, PendingApproval};

use crate::theme::{ui_font_family, ThemeMode};
use crate::views::lan_sync::approval_dialog::render_approval_dialog;
use crate::views::lan_sync::devices::render_paired_devices;
use crate::views::lan_sync::nearby::render_nearby_peers;
use crate::views::lan_sync::pairing::render_pairing_card;

pub struct LanSyncWindow {
    pub running: bool,
    pub global_auto_sync: bool,
    pub active_pin: Option<String>,
    pub nearby_peers: Vec<NearbyPeerSnapshot>,
    pub devices: Vec<LanDeviceView>,
    pub pending_approvals: Vec<PendingApproval>,
    pub status_events_seen: usize,
    pub theme_mode: ThemeMode,
}

impl LanSyncWindow {
    pub fn new(_window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self {
            running: true,
            global_auto_sync: true,
            active_pin: None,
            nearby_peers: Vec::new(),
            devices: Vec::new(),
            pending_approvals: Vec::new(),
            status_events_seen: 0,
            theme_mode: ThemeMode::System,
        }
    }

    /// 高优先级审批事件入队（去重，不受低优先级状态洪峰挤占）。
    pub fn push_pair_approval(&mut self, approval: PendingApproval, cx: &mut Context<Self>) {
        if !self
            .pending_approvals
            .iter()
            .any(|p| p.peer_id == approval.peer_id)
        {
            self.pending_approvals.push(approval);
        }
        cx.notify();
    }

    /// 低优先级遥测/发现状态洪峰：仅更新计数，绝不驱逐待审批请求。
    pub fn record_status_flood(&mut self, count: usize, cx: &mut Context<Self>) {
        self.status_events_seen = self.status_events_seen.saturating_add(count);
        cx.notify();
    }

    pub fn update_device_modes(
        &mut self,
        node_id: &str,
        send_mode: AutoSyncMode,
        recv_mode: AutoSyncMode,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(dev) = self.devices.iter_mut().find(|d| d.node_id == node_id) {
            dev.send_mode = send_mode;
            dev.recv_mode = recv_mode;
            cx.notify();
            true
        } else {
            false
        }
    }

    pub fn revoke_device(&mut self, node_id: &str, cx: &mut Context<Self>) -> bool {
        if let Some(dev) = self.devices.iter_mut().find(|d| d.node_id == node_id) {
            dev.revoked = true;
            self.pending_approvals.retain(|p| p.peer_id != node_id);
            cx.notify();
            true
        } else {
            false
        }
    }
}

impl Render for LanSyncWindow {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let system_dark = matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        let theme = self.theme_mode.resolve(system_dark);

        div()
            .size_full()
            .font_family(ui_font_family())
            .bg(theme.bg_app)
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(render_approval_dialog(&self.pending_approvals, theme))
            .child(render_pairing_card(
                self.running,
                self.global_auto_sync,
                self.active_pin.as_deref(),
                theme,
            ))
            .child(render_nearby_peers(&self.nearby_peers, theme))
            .child(render_paired_devices(&self.devices, theme))
    }
}
