// store/test_support.rs — #[cfg(test)] 共享测试 helper
#![cfg(test)]

use crate::store::Store;

/// mock 凭据库（secrets 内存后端）是进程级共享状态，凭据相关测试必须跨模块
/// 串行：各测试模块私有的 LOCK 互不感知，共享账户（legacy/cloud）上的
/// delete/put 会打断并发测试的读取断言，表现为偶发失败。
pub(crate) static KEYRING_MOCK_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 连接探针槽（见 store.rs 的 probe_new_connection）：测试在此挂一个回调，
/// Store 建出的每条新连接都会经过它。旧库启动追踪测试用它在每条连接上装
/// SQLite authorizer，从而覆盖 Store::new 内部自建的锚连接与迁移连接。
pub(crate) type ConnectionProbe = std::rc::Rc<dyn Fn(&rusqlite::Connection)>;
thread_local! {
    pub(crate) static CONNECTION_PROBE: std::cell::RefCell<Option<ConnectionProbe>> =
        const { std::cell::RefCell::new(None) };
}

/// 在作用域内安装连接探针；返回的守卫 Drop 时自动卸载（RAII，测试 panic 也不残留）。
pub(crate) fn with_connection_probe(probe: impl Fn(&rusqlite::Connection) + 'static) -> impl Drop {
    CONNECTION_PROBE.with(|slot| *slot.borrow_mut() = Some(std::rc::Rc::new(probe)));
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            CONNECTION_PROBE.with(|slot| *slot.borrow_mut() = None);
        }
    }
    Guard
}

/// 建一个全新的空临时目录（每次调用删除并重建，保证不残留上一轮的库），
/// 调用方自行决定库文件名。temp_store() 与旧库/新库 schema 测试共用。
pub(crate) fn temp_store_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ipaste-test-{}-{}",
        std::process::id(),
        uuid_like()
    ));
    // 目录名是「进程 id + 进程内计数器」，两段都可能重复：PID 会被系统回收，
    // 计数器每次运行都从 0 起，而临时目录从不清理。撞名时 create_dir_all 会
    // 静默复用上一轮留下的 test.db，于是上一轮的 settings / paired_devices
    // 直接渗进本轮断言（表现为看似无关的测试随机失败）。
    // 先整目录删掉，保证每个 temp_store() 都对应一个全新的库。
    if dir.exists() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub(crate) fn temp_store() -> Store {
    super::secrets::use_mock_backend_for_tests(); // 凭据库统一切内存 mock，不触真实系统库
    let dir = temp_store_dir();
    let db_path = dir.join("test.db");
    let store = Store::new(db_path).expect("store init");
    let conn = store.connect().expect("connect for cleanup");
    conn.execute("DELETE FROM category_items", [])
        .expect("clear category_items");
    conn.execute("DELETE FROM categories", [])
        .expect("clear categories");
    conn.execute("DELETE FROM clips", []).expect("clear clips");
    // settings / paired_devices 也必须清：上面的目录删除已经保证是空库，
    // 但这两张表一旦漏清就会以最隐蔽的方式污染断言（默认值测试拿到别人的值）。
    conn.execute("DELETE FROM settings", [])
        .expect("clear settings");
    conn.execute("DELETE FROM paired_devices", [])
        .expect("clear paired_devices");
    store
}

/// 临时目录名的唯一后缀。用进程内原子计数器而非纳秒时间戳：并行测试可能
/// 在同一纳秒调用 `temp_store()`（Windows 计时粒度下更常见），撞名后两个
/// 测试共享同一 `test.db`，触发 SQLite "database is locked" 的偶发失败。
pub(crate) fn uuid_like() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    COUNTER.fetch_add(1, Ordering::Relaxed).to_string()
}

pub(crate) fn seed_clip(conn: &rusqlite::Connection, clip_type: &str, preview: &str, text: &str) {
    conn.execute(
        "INSERT INTO clips (id, clip_type, content_hash, display_name, preview_text, text, source_app, last_captured_at, favorite_count, is_pinned)
         VALUES (?1, ?2, ?3, NULL, ?4, ?5, 'test', ?6, 0, 0)",
        rusqlite::params![
            crate::util::new_id(),
            clip_type,
            crate::util::hash_text(text),
            preview,
            text,
            chrono::Utc::now().to_rfc3339(),
        ],
    )
    .unwrap();
}

pub(crate) fn create_category(
    conn: &rusqlite::Connection,
    name: &str,
    color: &str,
    sort_order: i64,
) -> String {
    let id = crate::util::new_id();
    let now = chrono::Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO categories (id, name, color, sort_order, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
        rusqlite::params![id, name, color, sort_order, now],
    )
    .unwrap();
    id
}

pub(crate) fn seed_category_item(
    conn: &rusqlite::Connection,
    category_id: &str,
    clip_type: &str,
    preview: &str,
    text: &str,
) {
    let id = crate::util::new_id();
    let now = chrono::Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO category_items (id, category_id, clip_snapshot_id, clip_type, content_hash, display_name, preview_text, text, sort_order, created_at, updated_at, sync_state, is_pinned)
         VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6, ?7, 0, ?8, ?8, 'local', 0)",
        rusqlite::params![id, category_id, id, clip_type, crate::util::hash_text(text), preview, text, now],
    )
    .unwrap();
}

pub(crate) fn seed_n_clips(conn: &rusqlite::Connection, n: usize) {
    for i in 0..n {
        let text = format!("clip item {i} hello world");
        conn.execute(
            "INSERT INTO clips (id, clip_type, content_hash, display_name, preview_text, text, source_app, last_captured_at, favorite_count, is_pinned)
             VALUES (?1, 'text', ?2, NULL, ?3, ?4, 'bench', ?5, 0, 0)",
            rusqlite::params![
                format!("bench-clip-{i}"),
                crate::util::hash_text(&text),
                text,
                text,
                chrono::Utc::now().to_rfc3339(),
            ],
        )
        .unwrap();
    }
}
