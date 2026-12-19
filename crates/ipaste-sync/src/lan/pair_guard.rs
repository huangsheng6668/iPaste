//! 配对请求滑动窗口速率限制器（防暴力枚举 6 位 PIN）。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::lan::protocol::{PAIR_MAX_ATTEMPTS_PER_WINDOW, PAIR_RATE_WINDOW_SECS};

#[derive(Debug, Default)]
pub struct PairGuard {
    attempts: HashMap<String, Vec<Instant>>,
}

impl PairGuard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn check_and_record(&mut self, peer_id: &str, now: Instant) -> bool {
        let window = Duration::from_secs(PAIR_RATE_WINDOW_SECS);
        let bucket = self.attempts.entry(peer_id.to_string()).or_default();
        bucket.retain(|&ts| now.saturating_duration_since(ts) < window);
        if bucket.len() >= PAIR_MAX_ATTEMPTS_PER_WINDOW {
            return false;
        }
        bucket.push(now);
        true
    }

    pub fn reset(&mut self) {
        self.attempts.clear();
    }
}
