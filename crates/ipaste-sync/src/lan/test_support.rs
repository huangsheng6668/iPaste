//! 同步测试的公共辅助：独立的临时数据库 + 内存凭据库（不碰系统钥匙串）。

use std::sync::Arc;

use ipaste_core::credentials::InMemoryCredentialStore;
use ipaste_core::store::{Store, StorePaths};

/// 全新的空数据库；临时目录随返回的 Store 一起存活到测试结束。
pub(crate) fn temp_store() -> Store {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = Store::open(
        StorePaths::new(dir.path().join("test.db"), dir.path().join("clip-images")),
        Arc::new(InMemoryCredentialStore::new()),
    )
    .expect("store init");
    std::mem::forget(dir);
    store
}
