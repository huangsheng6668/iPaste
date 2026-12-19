use std::{
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use rusqlite::Connection;

mod categories;
mod clips;
pub(crate) mod devices; // lan_sync 读写已配对设备（信任表）
mod migrations;
pub(crate) mod rows;
pub(crate) mod secrets; // lan_sync::identity 读写设备身份私钥
mod settings;
mod sync;

#[cfg(test)]
pub(crate) mod test_support;

#[derive(Clone)]
pub struct Store {
    pub db_path: PathBuf,
    /// 常驻锚连接：只持有、不查询。职责：建库时一次性完成 WAL 切换
    /// （之后 connect() 不再逐连接执行 journal_mode pragma——那是 Windows 上
    /// 打开 -wal 的又一个竞态入口），并常驻持有库文件句柄。注意：文件删除
    /// 竞态的真正修复是每条连接的 PERSIST_WAL（见 persist_wal 注释）；
    /// 仅靠本连接并挡不住「连接关闭时删除 -wal/-shm」的路径。
    anchor: Arc<Mutex<Option<Connection>>>,
}

/// SQLITE_FCNTL_PERSIST_WAL（sqlite3.h 定义，libsqlite3-sys 未导出该符号 +
/// file_control 绑定，故此处自行声明；实现在 bundled 的 amalgamation 里）。
const SQLITE_FCNTL_PERSIST_WAL: std::os::raw::c_int = 10;

extern "C" {
    fn sqlite3_file_control(
        db: *mut rusqlite::ffi::sqlite3,
        z_db_name: *const std::os::raw::c_char,
        op: std::os::raw::c_int,
        p_arg: *mut std::os::raw::c_void,
    ) -> std::os::raw::c_int;
}

/// 禁止本连接在关闭时删除 -wal/-shm（SQLITE_FCNTL_PERSIST_WAL）。
///
/// 背景：WAL 库的「最后一个连接关闭」路径会删除 -wal/-shm；Windows 上这个
/// 删除与并发连接的重新打开/重建会互相干扰，而 winOpen 对读写创建失败会
/// **静默降级为只读**（sqlite3WalOpen 收到 SQLITE_OPEN_READONLY 后置
/// pWal->readOnly = WAL_RDONLY），该连接之后所有写事务都报
/// "attempt to write a readonly database"（SQLITE_READONLY / ext=8）——
/// 本文件 concurrent_connect_close_never_readonly 即稳定复现。PERSIST_WAL
/// 让关闭路径不再删除这两个文件（SQLite 官方为 Windows 场景提供的开关），
/// 删除/重建竞态从根源消失。标志按连接（文件对象）生效，故每条连接都要设。
fn persist_wal(conn: &Connection) -> Result<(), String> {
    let mut enabled: std::os::raw::c_int = 1;
    // SAFETY: 句柄来自活跃的 Connection；"main" 是本连接唯一库名；
    // 参数按 sqlite3_file_control 约定传入 *int。
    let rc = unsafe {
        sqlite3_file_control(
            conn.handle(),
            c"main".as_ptr().cast(),
            SQLITE_FCNTL_PERSIST_WAL,
            (&mut enabled as *mut std::os::raw::c_int).cast(),
        )
    };
    if rc != rusqlite::ffi::SQLITE_OK {
        return Err(format!("设置持久 WAL 失败（code {rc}）"));
    }
    Ok(())
}

/// 键位：source conn
///
/// 仅测试可见的连接探针挂点：Store::new 内部自行建锚连接与迁移连接，测试拿不到
/// 这些句柄；此处让每条新建连接经过一个 thread-local 回调，供旧库启动追踪测试
/// 安装 SQLite authorizer。生产构建下本函数为空操作，不产生任何代码。
#[cfg(test)]
fn probe_new_connection(conn: &Connection) {
    if let Some(probe) =
        crate::store::test_support::CONNECTION_PROBE.with(|slot| slot.borrow().clone())
    {
        probe(conn);
    }
}

/// 每操作连接（connect() 使用）：连接级配置——外键 + busy_timeout + PERSIST_WAL。
///
/// **刻意不含 `PRAGMA journal_mode = WAL`**：WAL 是数据库文件的持久属性，
/// 由 Store::new 的锚连接一次性切换并写入文件头，之后所有连接由 SQLite
/// 按文件头自动以 WAL 打开。
fn open_connection(db_path: &std::path::Path) -> Result<Connection, String> {
    let conn = Connection::open(db_path).map_err(|error| error.to_string())?;
    #[cfg(test)]
    probe_new_connection(&conn);
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(|error| error.to_string())?;
    // 多写方并发（v0.9.2 A3）：watcher 线程、N 个会话读任务与命令层各自
    // 持有独立连接，WAL 下写锁竞争时默认立即报 SQLITE_BUSY——捕获/收包会
    // 被整条丢弃。5s busy_timeout 让竞争方在 SQLite 内部排队重试。
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|error| error.to_string())?;
    // WAL + NORMAL：提交不再逐次 fsync（实测单条提交 ~1.8ms → ~0.01ms），
    // 仅在操作系统崩溃时可能丢最后几笔提交，应用崩溃不丢——剪贴板历史
    // 这类高频低价值写入是标准取舍（SQLite 官方对 WAL 的推荐组合）。
    conn.pragma_update(None, "synchronous", "NORMAL")
        .map_err(|error| error.to_string())?;
    persist_wal(&conn)?;
    Ok(conn)
}

/// 锚连接（Store::new / 兜底补齐使用）：在 open_connection 基础上做一次
/// WAL 切换。仅此一条路径执行 journal_mode pragma——见 open_connection 注释。
fn open_wal_connection(db_path: &std::path::Path) -> Result<Connection, String> {
    let conn = open_connection(db_path)?;
    conn.pragma_update(None, "journal_mode", "WAL")
        .map_err(|error| error.to_string())?;
    Ok(conn)
}

impl Store {
    pub(crate) fn new(db_path: PathBuf) -> Result<Self, String> {
        let is_first_launch = !db_path.exists();
        if let Some(parent) = db_path.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }

        // 锚连接先于一切建立：一次性完成 WAL 切换（见 Store.anchor 注释）。
        let anchor = open_wal_connection(&db_path)?;
        let store = Self {
            db_path,
            anchor: Arc::new(Mutex::new(Some(anchor))),
        };
        let conn = store.connect()?;
        store.migrate(&conn)?;
        // 一次性遗留清理（明文 Key 迁移 / 已移除引擎的凭据与占位行）：
        // 原先挂在设置读取路径上，读一次设置就写一次库/凭据库。
        store.cleanup_legacy_secrets(&conn);
        // 启动 GC：此刻 watcher / LAN 尚未启动，不存在「文件已写、行未插」的
        // 并发窗口；失败只记日志，不影响启动。
        if let Err(reason) = store.gc_orphan_image_files() {
            eprintln!("[image] 启动图片清理失败：{reason}");
        }
        if is_first_launch {
            store.seed_default_clips(&conn)?;
        }
        // 存量图片缩略图后台补齐：百张 4K 图约需十几秒，绝不能阻塞启动；
        // 新捕获在 save_image_bytes 内即时生成，这里只处理升级前的存量。
        if store.needs_image_thumbnail_backfill(&conn)? {
            let backfill_store = store.clone();
            let _ = std::thread::Builder::new()
                .name("thumbnail-backfill".to_string())
                .spawn(move || backfill_store.backfill_image_thumbnails());
        }
        Ok(store)
    }

    pub(crate) fn connect(&self) -> Result<Connection, String> {
        let conn = open_connection(&self.db_path)?;
        // 兜底：任何构造路径漏建锚时在此补齐（正常流程 Store::new 已建好）。
        let mut anchor = self.anchor.lock().map_err(|error| error.to_string())?;
        if anchor.is_none() {
            *anchor = Some(open_wal_connection(&self.db_path)?);
        }
        Ok(conn)
    }
}

#[cfg(test)]
mod tests {
    use super::Store;
    use crate::store::test_support::temp_store;

    #[test]
    fn store_initializes_empty() {
        let store = temp_store();
        let conn = store.connect().unwrap();
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM clips", [], |row| row.get(0))
            .unwrap();
        assert_eq!(
            count, 0,
            "temp_store() should yield a clean database with no seeded clips"
        );
    }

    /// 探测 bundled SQLite 是否带 FTS5（搜索优化的前置条件）。
    #[test]
    fn fts5_virtual_table_is_available() {
        let store = temp_store();
        let conn = store.connect().unwrap();
        conn.execute(
            "CREATE VIRTUAL TABLE fts_probe USING fts5(text, tokenize='trigram')",
            [],
        )
        .expect("bundled SQLite 应编译 FTS5");
        conn.execute("INSERT INTO fts_probe (text) VALUES ('你好世界 hello')", [])
            .unwrap();
        let hits: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM fts_probe WHERE fts_probe MATCH 'hello'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(hits, 1);
        // trigram 支持子串匹配（中英文皆是）
        let substring: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM fts_probe WHERE fts_probe MATCH '好世'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(substring, 0, "trigram 少于 3 字符无法命中（预期限制）");
    }

    /// 回归：并发高频 open→write/read→close 不得出现 "attempt to write a
    /// readonly database"。修复前 Store::connect 每条操作开关独立连接，
    /// Windows 上连接关闭路径删除/截断 -wal/-shm 与并发打开/重建竞态，winOpen
    /// 会静默降级为只读（见 persist_wal 注释）；修复 = PERSIST_WAL 常驻
    /// -wal/-shm + Store::new 锚连接一次性完成 WAL 切换（connect 不再重复
    /// 执行 journal_mode pragma）。LAN 集成测试（链接轮询 + 会话写库）即为
    /// 现实触发形态。
    #[test]
    fn concurrent_connect_close_never_readonly() {
        use std::sync::{Arc, Mutex};

        fn text_item(text: &str) -> crate::models::CapturedClipboardItem {
            crate::models::CapturedClipboardItem {
                clip_type: "text".to_string(),
                content_hash: crate::util::hash_text(text),
                preview_text: text.to_string(),
                text: text.to_string(),
                image_bytes: None,
                display_name: None,
            }
        }

        let store = Arc::new(temp_store());
        store
            .insert_captured_item(text_item("seed"))
            .expect("seed write");

        let failures = Arc::new(Mutex::new(Vec::<String>::new()));
        let mut handles = Vec::new();
        for t in 0..4u64 {
            // 写线程：连接快速开关
            let store = Arc::clone(&store);
            let failures = Arc::clone(&failures);
            handles.push(std::thread::spawn(move || {
                for i in 0..150u64 {
                    let text = format!("hammer-{t}-{i}");
                    if let Err(reason) = store.insert_captured_item(text_item(&text)) {
                        failures.lock().unwrap().push(reason);
                        return;
                    }
                }
            }));
        }
        for _ in 0..4u64 {
            // 读线程：同样连接快速开关（模拟链接任务的高频 get_paired_device 轮询）
            let store = Arc::clone(&store);
            let failures = Arc::clone(&failures);
            handles.push(std::thread::spawn(move || {
                for _ in 0..150u64 {
                    if let Err(reason) = store.list_paired_devices() {
                        failures.lock().unwrap().push(reason);
                        return;
                    }
                }
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        let failures = failures.lock().unwrap();
        assert!(
            failures.is_empty(),
            "并发连接开关出现失败 {} 条：{:?}",
            failures.len(),
            &failures[..failures.len().min(5)]
        );
    }

    /// 快捷动作功能已整体移除（GPUI 迁移 Task 1.1）。存量库里可能仍有用户
    /// 自己保存的 `automations` / `automation_runs` 两张表：产品规则是
    /// 「不查询、不改写、不清理、不归一化、不 DROP」——每一行都必须逐字节
    /// 保持原样。
    ///
    /// 本测试用**上一版本的 schema**手工建库（clips 已有 last_captured_at 但
    /// 尚无 display_name / is_pinned / clips_fts，时间戳仍是旧格式，paired_devices
    /// 没有 recv_auto_sync_mode——即老用户升级前的真实形态），再补上老动作表与数据
    /// （一条 running 状态、时间戳格式故意不规范、带确认哈希与 stdout/stderr 字节
    /// 的运行记录），然后反复打开（Store::new）。两层断言：
    /// - SQLite authorizer 证明启动路径**没有任何一条语句以这两张表为目标**；
    /// - 打开前后逐列比对两张表的行内容完全一致。
    /// 同时断言非动作的 schema 步骤（clips 列迁移 / FTS / 索引 / 设备列 /
    /// 时间戳规范化）在同一个旧库上确实执行了——「不碰动作表」不是靠「迁移
    /// 整体没跑」换来的。
    #[test]
    fn legacy_automation_tables_are_never_touched_on_open() {
        use crate::store::test_support::{temp_store_dir, with_connection_probe};
        use rusqlite::hooks::AuthAction;
        use std::sync::{Arc, Mutex};

        /// 上一版本的非动作 schema：clips 有 last_captured_at 但无 display_name /
        /// is_pinned，无 clips_fts 与迁移标记，时间戳为旧格式。
        const LEGACY_CLIPS_SCHEMA: &str = "
            CREATE TABLE clips (
                id TEXT PRIMARY KEY,
                clip_type TEXT NOT NULL,
                content_hash TEXT NOT NULL UNIQUE,
                preview_text TEXT NOT NULL,
                text TEXT NOT NULL,
                source_app TEXT,
                last_captured_at TEXT NOT NULL,
                favorite_count INTEGER NOT NULL DEFAULT 0
            );
            INSERT INTO clips (id, clip_type, content_hash, preview_text, text, source_app, last_captured_at, favorite_count)
            VALUES ('legacy-clip', 'text', 'legacy-clip-hash', 'old clip', 'old clip body', 'LegacyApp', '2024-01-03 04:05:06', 0);
            CREATE TABLE categories (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                color TEXT NOT NULL,
                sort_order INTEGER NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE category_items (
                id TEXT PRIMARY KEY,
                category_id TEXT NOT NULL,
                clip_snapshot_id TEXT NOT NULL,
                clip_type TEXT NOT NULL,
                content_hash TEXT NOT NULL,
                preview_text TEXT NOT NULL,
                text TEXT NOT NULL,
                sort_order INTEGER NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
            CREATE TABLE paired_devices (
                node_id TEXT PRIMARY KEY,
                device_name TEXT NOT NULL,
                relay_url TEXT,
                direct_addrs TEXT NOT NULL DEFAULT '[]',
                auto_sync_mode TEXT NOT NULL DEFAULT 'text_only',
                added_at TEXT NOT NULL,
                last_seen_at TEXT,
                revoked_at TEXT
            );";

        /// 老版本快捷动作的两张表 + 一条动作、一条运行记录。
        const LEGACY_ACTION_SCHEMA: &str = "
            CREATE TABLE automations (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                command TEXT NOT NULL,
                cwd TEXT,
                run_mode TEXT NOT NULL DEFAULT 'background',
                confirm_before_run INTEGER NOT NULL DEFAULT 0,
                close_panel_on_success INTEGER NOT NULL DEFAULT 0,
                sort_order INTEGER NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                confirmed_command_hash TEXT
            );
            CREATE TABLE automation_runs (
                id TEXT PRIMARY KEY,
                automation_id TEXT NOT NULL,
                status TEXT NOT NULL,
                exit_code INTEGER,
                stdout TEXT NOT NULL DEFAULT '',
                stderr TEXT NOT NULL DEFAULT '',
                started_at TEXT NOT NULL,
                finished_at TEXT,
                duration_ms INTEGER,
                FOREIGN KEY(automation_id) REFERENCES automations(id) ON DELETE CASCADE
            );
            CREATE INDEX idx_automations_sort_order ON automations(sort_order, created_at);
            CREATE INDEX idx_automation_runs_automation_started ON automation_runs(automation_id, started_at DESC);
            INSERT INTO automations (id, name, command, cwd, run_mode, confirm_before_run, close_panel_on_success, sort_order, created_at, updated_at, confirmed_command_hash)
            VALUES ('legacy-action', 'Old deploy', 'echo hello', NULL, 'background', 0, 1, 0, '2024-01-02 03:04:05', '2024-01-02 03:04:05', 'deadbeefhash');
            INSERT INTO automation_runs (id, automation_id, status, exit_code, stdout, stderr, started_at, finished_at, duration_ms)
            VALUES ('legacy-run', 'legacy-action', 'running', NULL, 'partial out', 'partial err', '2024-01-02 03:04:05', NULL, NULL);";

        /// 取动作相关的表名（Read/Insert/Update/Delete/Drop/Alter/CreateIndex/
        /// DropIndex 都带表名；Select/Transaction/Pragma 等与具体表无关的动作返回 None）。
        fn action_table(action: &AuthAction<'_>) -> Option<String> {
            match action {
                AuthAction::Read { table_name, .. }
                | AuthAction::Insert { table_name }
                | AuthAction::Update { table_name, .. }
                | AuthAction::Delete { table_name }
                | AuthAction::DropTable { table_name }
                | AuthAction::AlterTable { table_name, .. }
                | AuthAction::CreateIndex { table_name, .. }
                | AuthAction::DropIndex { table_name, .. } => Some((*table_name).to_string()),
                _ => None,
            }
        }

        /// 在连接上装 authorizer：任何以动作表为目标的动作记入 `seen`，一律放行
        /// （断言靠记录，不靠拦截——拦截会让启动路径因「表不存在」而走别的分支）。
        fn install_recorder(conn: &rusqlite::Connection, seen: Arc<Mutex<Vec<String>>>) {
            conn.authorizer(Some(move |ctx: rusqlite::hooks::AuthContext<'_>| {
                if let Some(table) = action_table(&ctx.action) {
                    if table == "automations" || table == "automation_runs" {
                        seen.lock().unwrap().push(format!("{:?}", ctx.action));
                    }
                }
                rusqlite::hooks::Authorization::Allow
            }));
        }

        /// 把两张表的全部列读成带类型标签的字符串矩阵（NULL 记作 "<NULL>"），
        /// 用于逐值比对；按原生类型读取，避免类型转换掩盖改动。
        fn snapshot_action_tables(
            conn: &rusqlite::Connection,
        ) -> (Vec<Vec<String>>, Vec<Vec<String>>) {
            fn read(conn: &rusqlite::Connection, sql: &str) -> Vec<Vec<String>> {
                fn cell(value: rusqlite::types::Value) -> String {
                    use rusqlite::types::Value;
                    match value {
                        Value::Null => "<NULL>".to_string(),
                        Value::Integer(v) => format!("i:{v}"),
                        Value::Real(v) => format!("r:{v}"),
                        Value::Text(v) => format!("t:{v}"),
                        Value::Blob(v) => format!("b:{v:?}"),
                    }
                }
                let mut stmt = conn.prepare(sql).unwrap();
                let column_count = stmt.column_count();
                let rows = stmt
                    .query_map([], |row| {
                        (0..column_count)
                            .map(|i| Ok(cell(row.get::<_, rusqlite::types::Value>(i)?)))
                            .collect::<rusqlite::Result<Vec<_>>>()
                    })
                    .unwrap();
                rows.collect::<rusqlite::Result<Vec<_>>>().unwrap()
            }
            let automations = read(
                conn,
                "SELECT id, name, command, cwd, run_mode, confirm_before_run, close_panel_on_success, sort_order, created_at, updated_at, confirmed_command_hash FROM automations ORDER BY id",
            );
            let runs = read(
                conn,
                "SELECT id, automation_id, status, exit_code, stdout, stderr, started_at, finished_at, duration_ms FROM automation_runs ORDER BY id",
            );
            (automations, runs)
        }

        let dir = temp_store_dir();
        let db_path = dir.join("legacy.db");
        {
            // 纯手工建旧库：不经 Store::new，保证起点确实是旧 schema。
            let conn = rusqlite::Connection::open(&db_path).unwrap();
            conn.execute_batch(LEGACY_CLIPS_SCHEMA).unwrap();
            conn.execute_batch(LEGACY_ACTION_SCHEMA).unwrap();
        }

        let before = snapshot_action_tables(&rusqlite::Connection::open(&db_path).unwrap());
        // 旧库起点自检：此刻 clips 缺新列、时间戳为旧格式、无 FTS——否则下面的
        // 「迁移已执行」断言是空的。
        {
            let conn = rusqlite::Connection::open(&db_path).unwrap();
            let new_cols: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('clips') WHERE name IN ('display_name', 'is_pinned')",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(new_cols, 0, "fixture 不应预建 clips 新列");
            let raw_ts: String = conn
                .query_row(
                    "SELECT last_captured_at FROM clips WHERE id = 'legacy-clip'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(raw_ts, "2024-01-03 04:05:06", "fixture 的时间戳应为旧格式");
            let fts: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE name = 'clips_fts'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(fts, 0, "fixture 不应预建 clips_fts");
        }

        // 探针守卫存活期间建出的每条连接（含 Store::new 内部的锚连接与迁移
        // 连接）都装上 authorizer；authorizer 在语句 prepare 阶段回调，任何
        // 以动作表为目标的读写/DDL 都会先经过这里再执行——被记录即违规。
        let touched: Arc<Mutex<Vec<String>>> = Arc::default();
        let recorder = Arc::clone(&touched);
        let _guard = with_connection_probe(move |conn| {
            install_recorder(conn, Arc::clone(&recorder));
        });
        let mut stores = Vec::new();
        for _ in 0..3 {
            stores.push(Store::new(db_path.clone()).expect("legacy store must open"));
        }
        drop(stores);
        drop(_guard);

        let after = snapshot_action_tables(&rusqlite::Connection::open(&db_path).unwrap());
        assert_eq!(
            before, after,
            "打开旧库不得改动 automations / automation_runs 的任何一行"
        );
        let touched = touched.lock().unwrap();
        assert!(
            touched.is_empty(),
            "启动路径有语句以动作表为目标：{:?}",
            touched
        );

        // 记录器自检：故意在一条新连接上读动作表，authorizer 必须能捕获——
        // 证明上面的「空」是因为确实没有语句触碰，而不是记录器从未生效。
        {
            let probe_seen: Arc<Mutex<Vec<String>>> = Arc::default();
            let conn = rusqlite::Connection::open(&db_path).unwrap();
            install_recorder(&conn, Arc::clone(&probe_seen));
            let _count: i64 = conn
                .query_row("SELECT COUNT(*) FROM automation_runs", [], |row| row.get(0))
                .unwrap();
            let probe_seen = probe_seen.lock().unwrap();
            assert!(
                probe_seen
                    .iter()
                    .any(|entry| entry.contains("automation_runs")),
                "authorizer 记录器自检失败，未捕获对 automation_runs 的读取：{probe_seen:?}"
            );
        }

        // 非动作的 schema 步骤在同一旧库上确实执行了。
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        let column_names = |table: &str| -> Vec<String> {
            let mut stmt = conn
                .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
                .unwrap();
            let names = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            names
        };
        // clips：补齐 display_name / is_pinned。
        let clips_columns = column_names("clips");
        assert!(
            clips_columns.contains(&"display_name".to_string()),
            "clips 应补 display_name"
        );
        assert!(
            clips_columns.contains(&"is_pinned".to_string()),
            "clips 应补 is_pinned"
        );
        // 时间戳规范化：旧库的 'YYYY-MM-DD HH:MM:SS' 已改为定长 '…Z'。
        let captured_at: String = conn
            .query_row(
                "SELECT last_captured_at FROM clips WHERE id = 'legacy-clip'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            captured_at, "2024-01-03T04:05:06Z",
            "非动作表的时间戳规范化应照常执行"
        );
        // FTS5 外部内容表 + 触发器。
        let fts_objects: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name IN ('clips_fts', 'clips_fts_ai', 'clips_fts_ad', 'clips_fts_au')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(fts_objects, 4, "clips FTS 表与触发器应已建立");
        let fts_hits: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM clips_fts WHERE clips_fts MATCH 'body'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(fts_hits, 1, "存量回填后旧片段应可被 FTS 命中");
        let fts_marker: String = conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'migrated_clips_fts'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(fts_marker, "1");
        // datetime() 表达式索引。
        let idx: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_clips_last_captured_at_dt'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(idx, 1, "clips datetime() 表达式索引应已建立");
        // 设备列迁移。
        let device_columns = column_names("paired_devices");
        assert!(
            device_columns.contains(&"recv_auto_sync_mode".to_string()),
            "paired_devices 应补 recv_auto_sync_mode"
        );
        // 分类表列迁移与一次性标记。
        let category_item_columns = column_names("category_items");
        assert!(
            category_item_columns.contains(&"is_pinned".to_string()),
            "category_items 应补 is_pinned"
        );
        let marker: String = conn
            .query_row(
                "SELECT value FROM settings WHERE key = '_recv_gate_materialized'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(marker, "1");
    }

    /// 新库不创建动作表：首启建库后 sqlite_master 中不得出现 automations /
    /// automation_runs 表或其索引。
    #[test]
    fn fresh_database_has_no_automation_tables() {
        use crate::store::test_support::temp_store_dir;

        let dir = temp_store_dir();
        let db_path = dir.join("fresh.db");
        let store = Store::new(db_path).expect("fresh store must open");
        let conn = store.connect().unwrap();
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name IN ('automations', 'automation_runs', 'idx_automations_sort_order', 'idx_automation_runs_automation_started')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 0, "新库不得创建动作表/索引");
    }
}
