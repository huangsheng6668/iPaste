//! 跨设备局域网同步核心服务（v6）：
//! - 票据/PIN 配对审批、速率限制与防重放；
//! - `paired_devices` 信任表与已撤销设备静默拒绝；
//! - 全局开关、按设备发送/接收三态（Off/TextOnly/All）、回环抑制与追加复制期间禁推；
//! - 确定性 `shutdown()` 清理全部发现表、活跃票据与待审批队列。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use ipaste_core::credentials::CredentialStore;
use ipaste_core::model::{AutoSyncMode, PairedDevice};
use thiserror::Error;

use crate::lan::discovery::{hash_pin, NearbyPeerSnapshot, NearbyPeerTable};
use crate::lan::identity::{DeviceIdentity, IdentityError};
use crate::lan::pair_guard::PairGuard;
use crate::lan::protocol::{
    PairRejectReason, SyncClipKind, SyncClipPayload, SyncFrame, PROTOCOL_VERSION,
};
use crate::lan::ticket::{ActiveTicket, PairingTicket};

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LanSyncError {
    #[error("{0}")]
    Identity(#[from] IdentityError),
    #[error("局域网同步未启动")]
    NotRunning,
    #[error("设备不存在：{0}")]
    UnknownDevice(String),
}

/// 脱敏设备视图（面向 GPUI，不含任何私钥或票据明文）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanDeviceView {
    pub node_id: String,
    pub device_name: String,
    pub send_mode: AutoSyncMode,
    pub recv_mode: AutoSyncMode,
    pub revoked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingApproval {
    pub peer_id: String,
    pub device_name: String,
}

pub struct LanSyncService {
    identity: DeviceIdentity,
    device_name: String,
    running: bool,
    global_auto_sync_enabled: bool,
    append_copy_merging: bool,
    active_ticket: Option<ActiveTicket>,
    active_pin: Option<String>,
    nearby: NearbyPeerTable,
    pair_guard: PairGuard,
    paired_devices: HashMap<String, PairedDevice>,
    pending_approvals: HashMap<String, PendingApproval>,
    /// 最近从远端接收并写回本地的内容哈希，用于回环抑制。
    recent_remote_hashes: HashSet<String>,
}

impl LanSyncService {
    pub fn new(
        device_name: String,
        credentials: &Arc<dyn CredentialStore>,
    ) -> Result<Self, LanSyncError> {
        let identity = DeviceIdentity::load_or_create(credentials)?;
        Ok(Self {
            identity,
            device_name,
            running: false,
            global_auto_sync_enabled: true,
            append_copy_merging: false,
            active_ticket: None,
            active_pin: None,
            nearby: NearbyPeerTable::new(),
            pair_guard: PairGuard::new(),
            paired_devices: HashMap::new(),
            pending_approvals: HashMap::new(),
            recent_remote_hashes: HashSet::new(),
        })
    }

    pub fn node_id(&self) -> &str {
        self.identity.node_id()
    }

    pub fn start(&mut self) {
        self.running = true;
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    /// 确定性关闭：清空活跃票据、PIN、发现缓存、待审批队列与速率表。
    pub fn shutdown(&mut self) {
        self.running = false;
        self.active_ticket = None;
        self.active_pin = None;
        self.nearby.clear();
        self.pending_approvals.clear();
        self.pair_guard.reset();
    }

    pub fn set_global_auto_sync(&mut self, enabled: bool) {
        self.global_auto_sync_enabled = enabled;
    }

    pub fn set_append_copy_merging(&mut self, merging: bool) {
        self.append_copy_merging = merging;
    }

    pub fn create_pairing_ticket(&mut self, ttl_secs: u64) -> Result<PairingTicket, LanSyncError> {
        if !self.running {
            return Err(LanSyncError::NotRunning);
        }
        let active = ActiveTicket::issue(
            self.identity.node_id().to_string(),
            self.device_name.clone(),
            ttl_secs,
        );
        let ticket = active.ticket.clone();
        self.active_ticket = Some(active);
        Ok(ticket)
    }

    pub fn start_pin_pairing(
        &mut self,
        pin: &str,
        ttl_secs: u64,
    ) -> Result<NearbyPeerSnapshot, LanSyncError> {
        let ticket = self.create_pairing_ticket(ttl_secs)?;
        self.active_pin = Some(pin.to_string());
        Ok(NearbyPeerSnapshot {
            protocol_version: PROTOCOL_VERSION,
            node_id: ticket.node_id,
            device_name: ticket.device_name,
            pin_hash: hash_pin(self.identity.node_id(), pin),
            token: ticket.token,
        })
    }

    pub fn record_nearby_broadcast(&mut self, snapshot: NearbyPeerSnapshot, now: Instant) {
        self.nearby.record_broadcast(snapshot, now);
    }

    pub fn list_nearby_peers(&mut self, now: Instant) -> Vec<NearbyPeerSnapshot> {
        self.nearby.active_peers(now)
    }

    /// 处理入站 `PairRequest`：已撤销设备静默拒绝且不进入 UI 审批；速率超限与无效/过期票据同样拒绝。
    pub fn handle_pair_request(
        &mut self,
        peer_id: &str,
        protocol_version: u32,
        token: &str,
        peer_device_name: &str,
        now: Instant,
    ) -> SyncFrame {
        if self
            .paired_devices
            .get(peer_id)
            .is_some_and(|d| d.revoked_at.is_some())
        {
            return SyncFrame::PairResponse {
                accepted: false,
                device_name: self.device_name.clone(),
                reason: Some(PairRejectReason::Revoked),
            };
        }
        if !self.pair_guard.check_and_record(peer_id, now) {
            return SyncFrame::PairResponse {
                accepted: false,
                device_name: self.device_name.clone(),
                reason: Some(PairRejectReason::RateLimited),
            };
        }
        let Some(active) = self.active_ticket.as_mut() else {
            return SyncFrame::PairResponse {
                accepted: false,
                device_name: self.device_name.clone(),
                reason: Some(PairRejectReason::TicketExpired),
            };
        };
        if let Err(reason) = active.verify_and_consume(protocol_version, token, now) {
            return SyncFrame::PairResponse {
                accepted: false,
                device_name: self.device_name.clone(),
                reason: Some(reason),
            };
        }
        self.pending_approvals.insert(
            peer_id.to_string(),
            PendingApproval {
                peer_id: peer_id.to_string(),
                device_name: peer_device_name.to_string(),
            },
        );
        SyncFrame::PairResponse {
            accepted: true,
            device_name: self.device_name.clone(),
            reason: None,
        }
    }

    pub fn pending_approvals(&self) -> Vec<PendingApproval> {
        self.pending_approvals.values().cloned().collect()
    }

    pub fn approve_pairing(&mut self, peer_id: &str) -> Result<PairedDevice, LanSyncError> {
        let pending = self
            .pending_approvals
            .remove(peer_id)
            .ok_or_else(|| LanSyncError::UnknownDevice(peer_id.to_string()))?;
        let device = PairedDevice {
            node_id: pending.peer_id.clone(),
            device_name: pending.device_name,
            relay_url: None,
            direct_addrs: Vec::new(),
            auto_sync_mode: AutoSyncMode::TextOnly,
            recv_auto_sync_mode: AutoSyncMode::TextOnly,
            added_at: chrono::Utc::now().to_rfc3339(),
            last_seen_at: None,
            revoked_at: None,
        };
        self.paired_devices.insert(pending.peer_id, device.clone());
        Ok(device)
    }

    pub fn reject_pairing(&mut self, peer_id: &str) -> bool {
        self.pending_approvals.remove(peer_id).is_some()
    }

    pub fn set_device_modes(
        &mut self,
        peer_id: &str,
        send_mode: AutoSyncMode,
        recv_mode: AutoSyncMode,
    ) -> Result<(), LanSyncError> {
        let device = self
            .paired_devices
            .get_mut(peer_id)
            .ok_or_else(|| LanSyncError::UnknownDevice(peer_id.to_string()))?;
        device.auto_sync_mode = send_mode;
        device.recv_auto_sync_mode = recv_mode;
        Ok(())
    }

    pub fn revoke_device(&mut self, peer_id: &str) -> Result<(), LanSyncError> {
        let device = self
            .paired_devices
            .get_mut(peer_id)
            .ok_or_else(|| LanSyncError::UnknownDevice(peer_id.to_string()))?;
        device.revoked_at = Some(chrono::Utc::now().to_rfc3339());
        self.pending_approvals.remove(peer_id);
        Ok(())
    }

    pub fn device_views(&self) -> Vec<LanDeviceView> {
        self.paired_devices
            .values()
            .map(|d| LanDeviceView {
                node_id: d.node_id.clone(),
                device_name: d.device_name.clone(),
                send_mode: d.auto_sync_mode,
                recv_mode: d.recv_auto_sync_mode,
                revoked: d.revoked_at.is_some(),
            })
            .collect()
    }

    /// 本地剪贴板捕获后，计算应当自动推送的目标节点 ID 列表（含全局开关、追加复制抑制、回环抑制与按设备发送模式）。
    pub fn plan_auto_push(&mut self, kind: SyncClipKind, content_hash: &str) -> Vec<String> {
        if !self.running || !self.global_auto_sync_enabled || self.append_copy_merging {
            return Vec::new();
        }
        // 回环抑制：刚从远端写入本地的内容绝不回弹推送
        if self.recent_remote_hashes.remove(content_hash) {
            return Vec::new();
        }
        self.paired_devices
            .values()
            .filter(|d| d.revoked_at.is_none())
            .filter(|d| kind.allowed_by_mode(d.auto_sync_mode))
            .map(|d| d.node_id.clone())
            .collect()
    }

    /// 处理远端 `ClipPush`：未信任或已撤销设备静默拒绝；按对端接收模式放行并登记回环抑制哈希。
    pub fn handle_remote_clip_push(
        &mut self,
        peer_id: &str,
        payload: &SyncClipPayload,
    ) -> SyncFrame {
        let Some(device) = self.paired_devices.get(peer_id) else {
            return SyncFrame::ClipTransferAck {
                transfer_id: payload.transfer_id.clone(),
                accepted: false,
                reason: Some("untrusted".to_string()),
            };
        };
        if device.revoked_at.is_some() {
            return SyncFrame::ClipTransferAck {
                transfer_id: payload.transfer_id.clone(),
                accepted: false,
                reason: Some("revoked".to_string()),
            };
        }
        if !payload.kind.allowed_by_mode(device.recv_auto_sync_mode) {
            return SyncFrame::ClipTransferAck {
                transfer_id: payload.transfer_id.clone(),
                accepted: false,
                reason: Some("mode_blocked".to_string()),
            };
        }
        self.recent_remote_hashes
            .insert(payload.content_hash.clone());
        SyncFrame::ClipTransferAck {
            transfer_id: payload.transfer_id.clone(),
            accepted: true,
            reason: None,
        }
    }
}
