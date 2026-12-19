//! 同局域网 6 位 PIN 发现表：维护 8s TTL 附近设备快照，不自动信任或自动配对。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::lan::protocol::{DISCOVERY_PEER_TTL_SECS, PROTOCOL_VERSION};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NearbyPeerSnapshot {
    pub protocol_version: u32,
    pub node_id: String,
    pub device_name: String,
    pub pin_hash: String,
    pub token: String,
}

#[derive(Debug, Clone)]
struct TrackedPeer {
    snapshot: NearbyPeerSnapshot,
    last_seen: Instant,
}

#[derive(Debug, Default)]
pub struct NearbyPeerTable {
    peers: HashMap<String, TrackedPeer>,
}

impl NearbyPeerTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_broadcast(&mut self, snapshot: NearbyPeerSnapshot, now: Instant) {
        if snapshot.protocol_version != PROTOCOL_VERSION {
            return;
        }
        self.peers.insert(
            snapshot.node_id.clone(),
            TrackedPeer {
                snapshot,
                last_seen: now,
            },
        );
    }

    pub fn prune_expired(&mut self, now: Instant) {
        let ttl = Duration::from_secs(DISCOVERY_PEER_TTL_SECS);
        self.peers
            .retain(|_, entry| now.saturating_duration_since(entry.last_seen) < ttl);
    }

    pub fn active_peers(&mut self, now: Instant) -> Vec<NearbyPeerSnapshot> {
        self.prune_expired(now);
        self.peers.values().map(|p| p.snapshot.clone()).collect()
    }

    pub fn clear(&mut self) {
        self.peers.clear();
    }
}

pub fn hash_pin(node_id: &str, pin: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(node_id.as_bytes());
    hasher.update(b":");
    hasher.update(pin.trim().as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}
