//! 重量资源的空闲卸载缓存：命中复用同一 `Arc`，空闲超过阈值后释放底层资源。
//! 与 Tauri/GPUI 解耦，卸载时机由调用方（巡检线程或定时器）通过 `unload_if_idle` 驱动。

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// 单槽缓存：保存一份 `Arc<T>` 与最近使用时刻。
/// 在飞的调用持有 `Arc` 克隆，卸载只丢弃缓存槽，底层资源随最后一个引用释放。
pub struct IdleCache<T> {
    idle_for: Duration,
    slot: Mutex<Option<(Arc<T>, Instant)>>,
}

impl<T> IdleCache<T> {
    /// `idle_for` 为空闲多久后可卸载。
    pub fn new(idle_for: Duration) -> Self {
        Self {
            idle_for,
            slot: Mutex::new(None),
        }
    }

    /// 取缓存实例：命中则刷新最近使用时刻并返回同一 `Arc`；未命中则调用 `build` 构建并写入。
    /// 构建期间持锁，避免并发首用重复构建；`build` 失败时不写入缓存。
    pub fn get_or_insert_with<E>(
        &self,
        build: impl FnOnce() -> Result<Arc<T>, E>,
    ) -> Result<Arc<T>, E> {
        let mut slot = self.lock();
        if let Some((cached, last_used)) = slot.as_mut() {
            *last_used = Instant::now();
            return Ok(Arc::clone(cached));
        }

        let built = build()?;
        *slot = Some((Arc::clone(&built), Instant::now()));
        Ok(built)
    }

    /// 以 `now` 为基准判断：空闲达到 `idle_for` 则释放缓存并返回 `true`；槽位为空或未超时返回 `false`。
    pub fn unload_if_idle(&self, now: Instant) -> bool {
        let mut slot = self.lock();
        let idle = slot
            .as_ref()
            .map(|(_, last_used)| now.saturating_duration_since(*last_used) >= self.idle_for)
            .unwrap_or(false);
        if idle {
            *slot = None;
        }
        idle
    }

    /// 锁中毒只发生在构建过程 panic：沿用槽内既有状态，不让一次 panic 永久禁用缓存。
    fn lock(&self) -> MutexGuard<'_, Option<(Arc<T>, Instant)>> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use super::*;

    /// 占位的重量资源：只用于验证缓存复用的是同一实例。
    struct Weights;

    fn build(count: &Cell<usize>) -> Result<Arc<Weights>, &'static str> {
        count.set(count.get() + 1);
        Ok(Arc::new(Weights))
    }

    #[test]
    fn idle_cache_unloads_after_timeout_only() {
        let cache = IdleCache::new(Duration::from_secs(60));
        let builds = Cell::new(0);
        let start = Instant::now();

        let first = cache.get_or_insert_with(|| build(&builds)).unwrap();
        assert_eq!(builds.get(), 1);

        // 未超时：不卸载，且下一次取复用同一实例
        assert!(!cache.unload_if_idle(start + Duration::from_secs(59)));
        let second = cache.get_or_insert_with(|| build(&builds)).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        assert_eq!(builds.get(), 1);

        // 超时：卸载，下一次取重新构建
        assert!(cache.unload_if_idle(start + Duration::from_secs(61)));
        let third = cache.get_or_insert_with(|| build(&builds)).unwrap();
        assert!(!Arc::ptr_eq(&first, &third));
        assert_eq!(builds.get(), 2);
    }
}
