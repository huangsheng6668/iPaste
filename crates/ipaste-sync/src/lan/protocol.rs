//! 跨设备局域网同步 v6 线格式协议契约（与既有 src-tauri v6 帧结构兼容）。

use ipaste_core::model::AutoSyncMode;
use serde::{Deserialize, Serialize};

pub const SYNC_ALPN: &[u8] = b"ipaste/sync/6";
pub const PROTOCOL_VERSION: u32 = 6;
pub const TICKET_TTL_SECONDS: u64 = 120;
pub const DISCOVERY_PEER_TTL_SECS: u64 = 8;
pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_SYNC_PAYLOAD_BYTES: usize = 10 * 1024 * 1024;
pub const PAIR_RATE_WINDOW_SECS: u64 = 60;
pub const PAIR_MAX_ATTEMPTS_PER_WINDOW: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PairRejectReason {
    TicketExpired,
    InvalidToken,
    ProtocolMismatch,
    RateLimited,
    Revoked,
    UserRejected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncClipKind {
    Text,
    Link,
    Color,
    Html,
    Image,
    File,
}

impl SyncClipKind {
    pub fn allowed_by_mode(self, mode: AutoSyncMode) -> bool {
        match mode {
            AutoSyncMode::Off => false,
            AutoSyncMode::TextOnly => {
                matches!(self, Self::Text | Self::Link | Self::Color | Self::Html)
            }
            AutoSyncMode::All => matches!(
                self,
                Self::Text | Self::Link | Self::Color | Self::Html | Self::Image
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncClipPayload {
    pub transfer_id: String,
    pub kind: SyncClipKind,
    pub content_hash: String,
    pub text: String,
    pub image_base64: Option<String>,
    pub display_name: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SyncFrame {
    PairRequest {
        protocol_version: u32,
        token: String,
        device_name: String,
    },
    PairResponse {
        accepted: bool,
        device_name: String,
        #[serde(default)]
        reason: Option<PairRejectReason>,
    },
    Hello {
        protocol_version: u32,
        device_name: String,
    },
    ClipPush {
        payload: SyncClipPayload,
    },
    ClipTransferAck {
        transfer_id: String,
        accepted: bool,
        #[serde(default)]
        reason: Option<String>,
    },
    Ping {
        seq: u64,
    },
    Pong {
        seq: u64,
    },
    DeviceRevoked,
}
