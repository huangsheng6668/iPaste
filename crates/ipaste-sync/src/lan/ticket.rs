//! 一次性配对票据：带 TTL 与单次消费防重放。

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::lan::protocol::{PairRejectReason, PROTOCOL_VERSION};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingTicket {
    pub protocol_version: u32,
    pub node_id: String,
    pub device_name: String,
    pub token: String,
}

#[derive(Debug, Clone)]
pub struct ActiveTicket {
    pub ticket: PairingTicket,
    expires_at: Instant,
    consumed: bool,
}

impl ActiveTicket {
    pub fn issue(node_id: String, device_name: String, ttl_secs: u64) -> Self {
        let token = Uuid::new_v4().simple().to_string();
        Self {
            ticket: PairingTicket {
                protocol_version: PROTOCOL_VERSION,
                node_id,
                device_name,
                token,
            },
            expires_at: Instant::now() + Duration::from_secs(ttl_secs),
            consumed: false,
        }
    }

    pub fn verify_and_consume(
        &mut self,
        protocol_version: u32,
        token: &str,
        now: Instant,
    ) -> Result<(), PairRejectReason> {
        if protocol_version != PROTOCOL_VERSION {
            return Err(PairRejectReason::ProtocolMismatch);
        }
        if self.consumed || now >= self.expires_at {
            return Err(PairRejectReason::TicketExpired);
        }
        if self.ticket.token != token {
            return Err(PairRejectReason::InvalidToken);
        }
        self.consumed = true;
        Ok(())
    }
}
