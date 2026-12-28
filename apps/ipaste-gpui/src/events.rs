//! 有界事件分发队列（Foundation Task 8）：
//! - 可合并事件（列表刷新、下载进度）在满队时覆盖合并，不阻塞后台线程；
//! - 不可丢失事件（配对审批、错误、粘贴结果）在满队时绝不静默丢弃（优先腾出可合并事件槽位，
//!   仍满时转入独立必达溢出队列保证可观测）。

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use ipaste_core::events::AppEvent;

#[derive(Debug)]
struct EventQueueInner {
    capacity: usize,
    queue: VecDeque<AppEvent>,
    critical_overflow: VecDeque<AppEvent>,
    coalesced_drops: usize,
}

#[derive(Clone, Debug)]
pub struct EventBus {
    inner: Arc<Mutex<EventQueueInner>>,
    wakeup: Arc<tokio::sync::Notify>,
}

impl EventBus {
    pub fn new(capacity: usize) -> Self {
        Self {
            wakeup: Arc::default(),
            inner: Arc::new(Mutex::new(EventQueueInner {
                capacity: capacity.max(1),
                queue: VecDeque::new(),
                critical_overflow: VecDeque::new(),
                coalesced_drops: 0,
            })),
        }
    }

    /// A single permit is enough: the app drains all queues after waking.
    pub fn wakeup(&self) -> Arc<tokio::sync::Notify> {
        Arc::clone(&self.wakeup)
    }

    pub fn publish(&self, event: AppEvent) {
        self.enqueue(event);
        self.wakeup.notify_one();
    }

    fn enqueue(&self, event: AppEvent) {
        let Ok(mut guard) = self.inner.lock() else {
            return;
        };

        if event.is_coalescable() {
            // 同类可合并事件直接替换旧项，避免列表刷新/进度堆积
            if let Some(pos) = guard
                .queue
                .iter()
                .position(|existing| same_coalesce_key(existing, &event))
            {
                guard.queue.remove(pos);
                guard.coalesced_drops += 1;
            }
            if guard.queue.len() >= guard.capacity {
                // 满队且没有同类可替换项时丢弃最旧的可合并事件
                if let Some(old_pos) = guard.queue.iter().position(AppEvent::is_coalescable) {
                    guard.queue.remove(old_pos);
                    guard.coalesced_drops += 1;
                    guard.queue.push_back(event);
                } else {
                    guard.coalesced_drops += 1;
                }
                return;
            }
            guard.queue.push_back(event);
            return;
        }

        // 不可丢弃事件（配对审批 / 错误 / 粘贴完成）：优先腾出可合并事件槽位
        if guard.queue.len() >= guard.capacity {
            if let Some(evict_pos) = guard.queue.iter().position(AppEvent::is_coalescable) {
                guard.queue.remove(evict_pos);
                guard.coalesced_drops += 1;
                guard.queue.push_back(event);
            } else {
                guard.critical_overflow.push_back(event);
            }
        } else {
            guard.queue.push_back(event);
        }
    }

    /// 消费当前全部待处理事件（先排空主队列，再排空必达溢出队列）。
    pub fn drain(&self) -> Vec<AppEvent> {
        let Ok(mut guard) = self.inner.lock() else {
            return Vec::new();
        };
        let mut out: Vec<AppEvent> = guard.queue.drain(..).collect();
        out.extend(guard.critical_overflow.drain(..));
        out
    }

    pub fn coalesced_drop_count(&self) -> usize {
        self.inner.lock().map(|g| g.coalesced_drops).unwrap_or(0)
    }
}

fn same_coalesce_key(a: &AppEvent, b: &AppEvent) -> bool {
    match (a, b) {
        (AppEvent::ListRefreshRequested { .. }, AppEvent::ListRefreshRequested { .. }) => true,
        (
            AppEvent::ProgressUpdated { task: ta, .. },
            AppEvent::ProgressUpdated { task: tb, .. },
        ) => ta == tb,
        _ => false,
    }
}
