//! `ipaste-core`：无 Tauri / 无 GPUI / 无 OS 依赖的核心领域、凭据契约与共享 SQLite Store。

pub mod capture;
pub mod credentials;
pub mod error;
pub mod events;
pub mod model;
pub mod store;
pub mod sync_policy;
pub mod util;
