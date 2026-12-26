//! 共享 SQLite Store（无 Tauri / 无 GPUI / 无 OS 路径硬编码）。
//!
//! 契约要点（Foundation Task 5 / Task 7）：
//! - 唯一构造入口：`Store::open(paths: StorePaths, credentials: Arc<dyn CredentialStore>) -> Result<Store, AppError>`；
//! - `StorePaths.db_path` 父目录不存在时 fail closed 报错（不静默创建未知目录或空库）；
//! - 保留 WAL、常驻锚连接、5s busy_timeout、NORMAL synchronous 与 Windows `SQLITE_FCNTL_PERSIST_WAL`；
//! - `Store::settings()` 始终返回脱敏后的 `AppSettings`；任何明文凭据解析都保持模块私有；
//! - 动作表（`automations` / `automation_runs`）永不创建、永不查询、永不修改、永不 DROP；
//! - `import_theme_preference_once` / `import_ocr_language_once` 仅在缺失时校验并写入一次。

pub mod backup;
pub mod devices;

pub use devices::ReceivedItem;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use chrono::{Duration as ChronoDuration, SecondsFormat, Utc};
use rusqlite::{params, Connection, OptionalExtension};

use crate::credentials::{CredentialSlot, CredentialStore, LEGACY_OPENAI_OCR_PROFILE_ID};
use crate::error::AppError;
use crate::model::{
    default_openai_ocr_prompts, AppSettings, AutoSyncMode, CapturedClipboardItem, Category,
    CategoryHitGroup, CategoryItem, ClipItem, ClipPage, CloudOcrPromptMessage, CloudOcrSettings,
    CloudSettings, CollectionKind, CoreSnapshot, Language, OcrEngine, OcrMode, OpenaiOcrProfile,
    PairedDevice, PanelLayout, PanelOpenBehavior, SearchResult, SettingsPatch,
};
use crate::util::{
    clean_append_copy_timeout_minutes, clean_category_name, clean_clip_type_filter,
    clean_display_name, clean_language, clean_ocr_engine, clean_ocr_language_preference,
    clean_ocr_mode, clean_openai_base_url, clean_openai_model, clean_panel_layout,
    clean_panel_open_behavior, clean_retention_days, clean_shortcut_portable,
    clean_theme_preference, hash_text, is_local_noauth_endpoint, new_id, now, preview,
    resolve_secret_input, safe_filename, ResolvedSecret, CLIP_PAGE_SIZE,
    DEFAULT_APPEND_COPY_TIMEOUT_MINUTES, DEFAULT_OCR_SHORTCUT, DEFAULT_RETENTION_DAYS,
    DEFAULT_SHORTCUT, MASKED_SECRET_SENTINEL,
};

/// 显式数据库与图片目录路径（由 `ipaste-platform` 解析后传入，core 不猜路径）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorePaths {
    pub db_path: PathBuf,
    pub image_dir: PathBuf,
}

impl StorePaths {
    pub fn new(db_path: PathBuf, image_dir: PathBuf) -> Self {
        Self { db_path, image_dir }
    }
}

/// SQLITE_FCNTL_PERSIST_WAL（同旧 `src-tauri/src/store.rs`）。
const SQLITE_FCNTL_PERSIST_WAL: std::os::raw::c_int = 10;

extern "C" {
    fn sqlite3_file_control(
        db: *mut rusqlite::ffi::sqlite3,
        z_db_name: *const std::os::raw::c_char,
        op: std::os::raw::c_int,
        p_arg: *mut std::os::raw::c_void,
    ) -> std::os::raw::c_int;
}

fn persist_wal(conn: &Connection) -> Result<(), AppError> {
    let mut enabled: std::os::raw::c_int = 1;
    let rc = unsafe {
        sqlite3_file_control(
            conn.handle(),
            c"main".as_ptr().cast(),
            SQLITE_FCNTL_PERSIST_WAL,
            (&mut enabled as *mut std::os::raw::c_int).cast(),
        )
    };
    if rc != rusqlite::ffi::SQLITE_OK {
        return Err(AppError::store(format!("设置持久 WAL 失败（code {rc}）")));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) type ConnectionProbe = std::rc::Rc<dyn Fn(&Connection)>;

#[cfg(test)]
thread_local! {
    pub(crate) static CONNECTION_PROBE: std::cell::RefCell<Option<ConnectionProbe>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn with_connection_probe(probe: impl Fn(&Connection) + 'static) -> impl Drop {
    CONNECTION_PROBE.with(|slot| *slot.borrow_mut() = Some(std::rc::Rc::new(probe)));
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            CONNECTION_PROBE.with(|slot| *slot.borrow_mut() = None);
        }
    }
    Guard
}

#[cfg(test)]
fn probe_new_connection(conn: &Connection) {
    if let Some(probe) = CONNECTION_PROBE.with(|slot| slot.borrow().clone()) {
        probe(conn);
    }
}

fn open_connection(db_path: &Path) -> Result<Connection, AppError> {
    let conn = Connection::open(db_path).map_err(|e| AppError::store(e.to_string()))?;
    #[cfg(test)]
    probe_new_connection(&conn);
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(|e| AppError::store(e.to_string()))?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(|e| AppError::store(e.to_string()))?;
    conn.pragma_update(None, "synchronous", "NORMAL")
        .map_err(|e| AppError::store(e.to_string()))?;
    persist_wal(&conn)?;
    Ok(conn)
}

fn open_wal_connection(db_path: &Path) -> Result<Connection, AppError> {
    let conn = open_connection(db_path)?;
    conn.pragma_update(None, "journal_mode", "WAL")
        .map_err(|e| AppError::store(e.to_string()))?;
    Ok(conn)
}

#[derive(Clone)]
pub struct Store {
    paths: StorePaths,
    credentials: Arc<dyn CredentialStore>,
    anchor: Arc<Mutex<Option<Connection>>>,
}

impl Store {
    /// 共享 Store 唯一构造入口：
    /// - 要求 `paths.db_path` 的父目录已存在（缺失时 fail closed 报错，不静默回落空目录）；
    /// - 不创建也不触碰已退役的 `automations` / `automation_runs` 表。
    pub fn open(
        paths: StorePaths,
        credentials: Arc<dyn CredentialStore>,
    ) -> Result<Self, AppError> {
        let parent = paths
            .db_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| AppError::path_resolution("数据库路径缺少父目录"))?;
        if !parent.exists() {
            return Err(AppError::path_resolution(format!(
                "数据库父目录不存在（拒绝静默初始化空库）：{}",
                parent.display()
            )));
        }

        // 若既有数据库文件非空，启动前先校验 16 字节 SQLite 魔数头，损坏时 fail closed 保留现场
        if let Ok(meta) = fs::metadata(&paths.db_path) {
            if meta.len() > 0 {
                use std::io::Read as _;
                let mut header = [0u8; 16];
                let mut f = fs::File::open(&paths.db_path)
                    .map_err(|e| AppError::store(format!("读取数据库文件头失败：{e}")))?;
                let n = f
                    .read(&mut header)
                    .map_err(|e| AppError::store(format!("读取数据库文件头失败：{e}")))?;
                if n < 16 || &header != b"SQLite format 3\0" {
                    return Err(AppError::store(
                        "数据库文件头已损坏（非有效 SQLite 文件），已阻止打开并保留现场",
                    ));
                }
            }
        }

        let anchor = open_wal_connection(&paths.db_path)?;
        let store = Self {
            paths,
            credentials,
            anchor: Arc::new(Mutex::new(Some(anchor))),
        };
        let conn = store.connect()?;
        store.migrate(&conn)?;
        Ok(store)
    }

    pub fn paths(&self) -> &StorePaths {
        &self.paths
    }

    pub fn connect(&self) -> Result<Connection, AppError> {
        let conn = open_connection(&self.paths.db_path)?;
        let mut anchor = self
            .anchor
            .lock()
            .map_err(|e| AppError::store(e.to_string()))?;
        if anchor.is_none() {
            *anchor = Some(open_wal_connection(&self.paths.db_path)?);
        }
        Ok(conn)
    }

    fn migrate(&self, conn: &Connection) -> Result<(), AppError> {
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS clips (
                id TEXT PRIMARY KEY,
                clip_type TEXT NOT NULL,
                content_hash TEXT NOT NULL UNIQUE,
                display_name TEXT,
                preview_text TEXT NOT NULL,
                text TEXT NOT NULL,
                source_app TEXT,
                last_captured_at TEXT NOT NULL,
                favorite_count INTEGER NOT NULL DEFAULT 0,
                is_pinned INTEGER NOT NULL DEFAULT 0
            );

            DROP INDEX IF EXISTS idx_clips_last_captured_at;
            CREATE INDEX IF NOT EXISTS idx_clips_last_captured_at_dt
                ON clips(datetime(last_captured_at) DESC);

            CREATE TABLE IF NOT EXISTS categories (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                color TEXT NOT NULL,
                sort_order INTEGER NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS category_items (
                id TEXT PRIMARY KEY,
                category_id TEXT NOT NULL,
                clip_snapshot_id TEXT NOT NULL,
                clip_type TEXT NOT NULL,
                content_hash TEXT NOT NULL,
                display_name TEXT,
                preview_text TEXT NOT NULL,
                text TEXT NOT NULL,
                sort_order INTEGER NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                sync_state TEXT NOT NULL DEFAULT 'local',
                is_pinned INTEGER NOT NULL DEFAULT 0,
                FOREIGN KEY(category_id) REFERENCES categories(id) ON DELETE CASCADE
            );

            CREATE UNIQUE INDEX IF NOT EXISTS idx_category_items_unique_clip
                ON category_items(category_id, content_hash);
            CREATE INDEX IF NOT EXISTS idx_category_items_category
                ON category_items(category_id, sort_order);

            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS paired_devices (
                node_id TEXT PRIMARY KEY,
                device_name TEXT NOT NULL,
                relay_url TEXT,
                direct_addrs TEXT NOT NULL DEFAULT '[]',
                auto_sync_mode TEXT NOT NULL DEFAULT 'text_only',
                added_at TEXT NOT NULL,
                last_seen_at TEXT,
                revoked_at TEXT
            );

            CREATE TABLE IF NOT EXISTS sync_tombstones (
                entity TEXT NOT NULL,
                entity_id TEXT NOT NULL,
                created_at TEXT NOT NULL,
                PRIMARY KEY(entity, entity_id)
            );
            ",
        )
        .map_err(|e| AppError::store(e.to_string()))?;

        add_column_if_missing(conn, "clips", "display_name", "TEXT")?;
        add_column_if_missing(conn, "clips", "is_pinned", "INTEGER NOT NULL DEFAULT 0")?;
        add_column_if_missing(conn, "category_items", "display_name", "TEXT")?;
        add_column_if_missing(
            conn,
            "category_items",
            "is_pinned",
            "INTEGER NOT NULL DEFAULT 0",
        )?;
        add_column_if_missing(
            conn,
            "paired_devices",
            "recv_auto_sync_mode",
            "TEXT NOT NULL DEFAULT 'text_only'",
        )?;
        materialize_auto_push_master_for_upgrades(conn)?;
        normalize_timestamp_columns(conn)?;
        setup_clips_fts(conn)?;
        Ok(())
    }

    // ------------------------------------------------------------------------
    // 设置读取（公开入口始终脱敏）与写入
    // ------------------------------------------------------------------------

    pub(super) fn setting_value_with_conn(
        &self,
        conn: &Connection,
        key: &str,
    ) -> Result<Option<String>, AppError> {
        conn.query_row(
            "SELECT value FROM settings WHERE key = ?1",
            params![key],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(|e| AppError::store(e.to_string()))
    }

    fn upsert_setting_with_conn(
        &self,
        conn: &Connection,
        key: &str,
        value: &str,
    ) -> Result<(), AppError> {
        conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )
        .map_err(|e| AppError::store(e.to_string()))?;
        Ok(())
    }

    /// 公开设置读取：始终脱敏，绝不向 UI 或外部 DTO 暴露明文 API Key。
    pub fn settings(&self) -> Result<AppSettings, AppError> {
        let conn = self.connect()?;
        self.settings_masked_with_conn(&conn)
    }

    /// OpenAI 兼容 OCR 的明文配置（含各接口的真实 API Key 与共用提示词）。
    ///
    /// 仅供后台工作线程在发起识别请求时读取并直接使用；调用方不得把它传回界面层、
    /// 写入日志或放进事件。与 [`Self::settings`] 的区别只在密钥不再脱敏。
    pub fn cloud_ocr_unmasked(&self) -> Result<CloudOcrSettings, AppError> {
        let conn = self.connect()?;
        self.cloud_ocr_settings_unmasked_private(&conn)
    }

    fn settings_masked_with_conn(&self, conn: &Connection) -> Result<AppSettings, AppError> {
        let mut settings = self.settings_unmasked_private(conn)?;
        mask_app_settings_secrets(&mut settings);
        Ok(settings)
    }

    /// 私有明文设置组装（仅限 crate 内部消费，永不导出为 pub）。
    fn settings_unmasked_private(&self, conn: &Connection) -> Result<AppSettings, AppError> {
        let shortcut = self
            .setting_value_with_conn(conn, "shortcut")?
            .and_then(|v| clean_shortcut_portable(v).ok())
            .unwrap_or_else(|| DEFAULT_SHORTCUT.to_string());
        let stored_ocr = self
            .setting_value_with_conn(conn, "ocr_shortcut")?
            .and_then(|v| clean_shortcut_portable(v).ok())
            .unwrap_or_else(|| DEFAULT_OCR_SHORTCUT.to_string());
        let ocr_shortcut = if stored_ocr == shortcut {
            DEFAULT_OCR_SHORTCUT.to_string()
        } else {
            stored_ocr
        };

        let retention_days = self
            .setting_value_with_conn(conn, "retention_days")?
            .and_then(|v| v.parse::<i64>().ok())
            .and_then(|d| clean_retention_days(d).ok())
            .unwrap_or(DEFAULT_RETENTION_DAYS);

        let append_copy_timeout_minutes = self
            .setting_value_with_conn(conn, "append_copy_timeout_minutes")?
            .and_then(|v| v.parse::<i64>().ok())
            .and_then(|m| clean_append_copy_timeout_minutes(m).ok())
            .unwrap_or(DEFAULT_APPEND_COPY_TIMEOUT_MINUTES);

        let panel_open_behavior = self
            .setting_value_with_conn(conn, "panel_open_behavior")?
            .and_then(|v| PanelOpenBehavior::from_db_str(&v))
            .unwrap_or_else(PanelOpenBehavior::default_value);

        let panel_layout = self
            .setting_value_with_conn(conn, "panel_layout")?
            .and_then(|v| PanelLayout::from_db_str(&v))
            .unwrap_or_else(PanelLayout::default_value);

        let ocr_mode = self
            .setting_value_with_conn(conn, "ocr_mode")?
            .and_then(|v| OcrMode::from_db_str(&v))
            .unwrap_or_else(OcrMode::default_value);

        let ocr_engine = self
            .setting_value_with_conn(conn, "ocr_engine")?
            .and_then(|v| OcrEngine::from_db_str(&v))
            .unwrap_or_else(OcrEngine::default_value);

        let language = self
            .setting_value_with_conn(conn, "language")?
            .and_then(|v| Language::from_db_str(&v))
            .unwrap_or_else(Language::default_value);

        let cloud = self.cloud_settings_unmasked_private(conn)?;
        let cloud_ocr = self.cloud_ocr_settings_unmasked_private(conn)?;

        Ok(AppSettings {
            shortcut,
            ocr_shortcut,
            retention_days,
            append_copy_timeout_minutes,
            panel_open_behavior,
            panel_layout,
            ocr_mode,
            ocr_engine,
            language,
            cloud,
            cloud_ocr,
        })
    }

    fn cloud_settings_unmasked_private(
        &self,
        conn: &Connection,
    ) -> Result<CloudSettings, AppError> {
        let api_address = self
            .setting_value_with_conn(conn, "cloud_api_address")?
            .unwrap_or_default();
        let stored_legacy = self
            .setting_value_with_conn(conn, "cloud_api_key")?
            .unwrap_or_default();
        let api_key = if stored_legacy.is_empty() {
            self.credentials
                .read_api_key(&CredentialSlot::CloudSyncApiKey)
                .ok()
                .flatten()
                .unwrap_or_default()
        } else {
            stored_legacy
        };
        let last_connected_at = self.setting_value_with_conn(conn, "cloud_last_connected_at")?;
        let enabled = !api_address.is_empty() && !api_key.is_empty();
        Ok(CloudSettings {
            api_address,
            api_key,
            enabled,
            last_connected_at,
        })
    }

    fn cloud_ocr_settings_unmasked_private(
        &self,
        conn: &Connection,
    ) -> Result<CloudOcrSettings, AppError> {
        let profiles_json = self.setting_value_with_conn(conn, "openai_ocr_profiles")?;
        let mut profiles: Vec<OpenaiOcrProfile> = profiles_json
            .as_deref()
            .and_then(|raw| serde_json::from_str::<Vec<OpenaiOcrProfile>>(raw).ok())
            .unwrap_or_default();

        if profiles.is_empty() {
            let base_url = self
                .setting_value_with_conn(conn, "openai_ocr_base_url")?
                .unwrap_or_default();
            let model = self
                .setting_value_with_conn(conn, "openai_ocr_model")?
                .unwrap_or_default();
            let key = self
                .credentials
                .read_api_key(&CredentialSlot::OpenAiOcrProfileKey {
                    profile_id: LEGACY_OPENAI_OCR_PROFILE_ID.to_string(),
                })
                .ok()
                .flatten()
                .unwrap_or_default();
            if !base_url.is_empty() || !model.is_empty() || !key.is_empty() {
                profiles.push(OpenaiOcrProfile {
                    id: LEGACY_OPENAI_OCR_PROFILE_ID.to_string(),
                    name: "Default".to_string(),
                    base_url,
                    model,
                    has_api_key: !key.is_empty(),
                    api_key: key,
                });
            }
        } else {
            for p in &mut profiles {
                let key = self
                    .credentials
                    .read_api_key(&CredentialSlot::OpenAiOcrProfileKey {
                        profile_id: p.id.clone(),
                    })
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                p.has_api_key = !key.is_empty();
                p.api_key = key;
            }
        }

        let active_id = self
            .setting_value_with_conn(conn, "openai_ocr_active_profile")?
            .or(self.setting_value_with_conn(conn, "openai_ocr_active_profile_id")?)
            .filter(|id| profiles.iter().any(|p| p.id == *id))
            .or_else(|| profiles.first().map(|p| p.id.clone()))
            .unwrap_or_default();

        let active = profiles.iter().find(|p| p.id == active_id);
        let openai_base_url = active.map(|p| p.base_url.clone()).unwrap_or_default();
        let openai_model = active.map(|p| p.model.clone()).unwrap_or_default();
        let openai_api_key = active.map(|p| p.api_key.clone()).unwrap_or_default();
        let configured = profiles.iter().any(|p| {
            !p.base_url.trim().is_empty()
                && !p.model.trim().is_empty()
                && (!p.api_key.trim().is_empty() || is_local_noauth_endpoint(&p.base_url))
        });

        let custom_prompts: Vec<CloudOcrPromptMessage> = self
            .setting_value_with_conn(conn, "openai_ocr_prompts")?
            .or(self.setting_value_with_conn(conn, "cloud_ocr_custom_prompts")?)
            .as_deref()
            .and_then(|raw| serde_json::from_str::<Vec<CloudOcrPromptMessage>>(raw).ok())
            .filter(|list| !list.is_empty())
            .unwrap_or_else(default_openai_ocr_prompts);

        Ok(CloudOcrSettings {
            openai_base_url,
            openai_model,
            openai_api_key,
            openai_profiles: profiles,
            active_openai_profile_id: active_id,
            custom_prompts,
            configured,
        })
    }

    /// 批量应用设置增量补丁并返回脱敏后的 `AppSettings`。
    pub fn apply_settings_patch(&self, patch: SettingsPatch) -> Result<AppSettings, AppError> {
        let conn = self.connect()?;
        if let Some(days) = patch.retention_days {
            let cleaned = clean_retention_days(days).map_err(AppError::invalid_input)?;
            self.upsert_setting_with_conn(&conn, "retention_days", &cleaned.to_string())?;
            self.prune_expired_with_conn(&conn, cleaned)?;
        }
        if let Some(minutes) = patch.append_copy_timeout_minutes {
            let cleaned =
                clean_append_copy_timeout_minutes(minutes).map_err(AppError::invalid_input)?;
            self.upsert_setting_with_conn(
                &conn,
                "append_copy_timeout_minutes",
                &cleaned.to_string(),
            )?;
        }
        if let Some(behavior) = patch.panel_open_behavior {
            let cleaned = clean_panel_open_behavior(behavior.as_db_str().to_string())
                .map_err(AppError::invalid_input)?;
            self.upsert_setting_with_conn(&conn, "panel_open_behavior", &cleaned)?;
        }
        if let Some(layout) = patch.panel_layout {
            let cleaned = clean_panel_layout(layout.as_db_str().to_string())
                .map_err(AppError::invalid_input)?;
            self.upsert_setting_with_conn(&conn, "panel_layout", &cleaned)?;
        }
        if let Some(mode) = patch.ocr_mode {
            let cleaned =
                clean_ocr_mode(mode.as_db_str().to_string()).map_err(AppError::invalid_input)?;
            self.upsert_setting_with_conn(&conn, "ocr_mode", &cleaned)?;
        }
        if let Some(engine) = patch.ocr_engine {
            let cleaned = clean_ocr_engine(engine.as_db_str().to_string())
                .map_err(AppError::invalid_input)?;
            self.upsert_setting_with_conn(&conn, "ocr_engine", &cleaned)?;
        }
        if let Some(language) = patch.language {
            let cleaned = clean_language(language.as_db_str().to_string())
                .map_err(AppError::invalid_input)?;
            self.upsert_setting_with_conn(&conn, "language", &cleaned)?;
        }
        self.settings_masked_with_conn(&conn)
    }

    pub fn update_shortcut(&self, shortcut: String) -> Result<AppSettings, AppError> {
        let cleaned = clean_shortcut_portable(shortcut).map_err(AppError::invalid_input)?;
        let conn = self.connect()?;
        self.upsert_setting_with_conn(&conn, "shortcut", &cleaned)?;
        self.settings_masked_with_conn(&conn)
    }

    pub fn update_ocr_shortcut(&self, shortcut: String) -> Result<AppSettings, AppError> {
        let cleaned = clean_shortcut_portable(shortcut).map_err(AppError::invalid_input)?;
        let conn = self.connect()?;
        self.upsert_setting_with_conn(&conn, "ocr_shortcut", &cleaned)?;
        self.settings_masked_with_conn(&conn)
    }

    pub fn update_ocr_language_preference(&self, raw_lang: &str) -> Result<String, AppError> {
        let cleaned = clean_ocr_language_preference(raw_lang).map_err(AppError::invalid_input)?;
        let conn = self.connect()?;
        self.upsert_setting_with_conn(&conn, "ocr_language_preference", &cleaned)?;
        Ok(cleaned)
    }

    fn write_openai_ocr_profiles_with_conn(
        &self,
        conn: &Connection,
        profiles: &[OpenaiOcrProfile],
        active_profile_id: &str,
    ) -> Result<(), AppError> {
        let mut stored = profiles.to_vec();
        for profile in &mut stored {
            profile.api_key.clear();
        }
        let profiles_json = serde_json::to_string(&stored)
            .map_err(|e| AppError::store(format!("序列化 OCR 端点失败：{e}")))?;
        let active = profiles.iter().find(|p| p.id == active_profile_id);
        for (key, value) in [
            ("openai_ocr_profiles", profiles_json),
            ("openai_ocr_active_profile", active_profile_id.to_string()),
            (
                "openai_ocr_active_profile_id",
                active_profile_id.to_string(),
            ),
            (
                "openai_ocr_base_url",
                active.map(|p| p.base_url.clone()).unwrap_or_default(),
            ),
            (
                "openai_ocr_model",
                active.map(|p| p.model.clone()).unwrap_or_default(),
            ),
            ("openai_api_key", String::new()),
        ] {
            self.upsert_setting_with_conn(conn, key, &value)?;
        }
        Ok(())
    }

    fn save_openai_ocr_prompts_with_conn(
        &self,
        conn: &Connection,
        prompts: Option<Vec<CloudOcrPromptMessage>>,
    ) -> Result<(), AppError> {
        let Some(list) = prompts else {
            return Ok(());
        };
        let filtered: Vec<CloudOcrPromptMessage> = list
            .into_iter()
            .filter_map(|m| {
                let content = m.content.trim().to_string();
                if content.is_empty() {
                    return None;
                }
                let role = if m.role.trim().eq_ignore_ascii_case("system") {
                    "system".to_string()
                } else {
                    "user".to_string()
                };
                Some(CloudOcrPromptMessage { role, content })
            })
            .collect();
        let effective = if filtered.is_empty() {
            default_openai_ocr_prompts()
        } else {
            filtered
        };
        let prompts_json = serde_json::to_string(&effective)
            .map_err(|e| AppError::store(format!("序列化 OCR Prompt 失败：{e}")))?;
        self.upsert_setting_with_conn(conn, "openai_ocr_prompts", &prompts_json)?;
        self.upsert_setting_with_conn(conn, "cloud_ocr_custom_prompts", &prompts_json)?;
        Ok(())
    }

    /// 单独保存所有 OpenAI 兼容 OCR 端点共用的 Prompt 消息列表，返回脱敏设置。
    pub fn save_openai_ocr_prompts(
        &self,
        prompts: Vec<CloudOcrPromptMessage>,
    ) -> Result<AppSettings, AppError> {
        let conn = self.connect()?;
        self.save_openai_ocr_prompts_with_conn(&conn, Some(prompts))?;
        self.settings_masked_with_conn(&conn)
    }

    /// 新增或更新一个 OpenAI 兼容 OCR 接口（明文 API Key 仅写入系统凭据库，返回脱敏设置）。
    pub fn save_openai_ocr_profile(
        &self,
        profile: OpenaiOcrProfile,
        prompts: Option<Vec<CloudOcrPromptMessage>>,
    ) -> Result<AppSettings, AppError> {
        let base_url = clean_openai_base_url(profile.base_url).map_err(AppError::invalid_input)?;
        let model = clean_openai_model(profile.model).map_err(AppError::invalid_input)?;
        let raw_api_key = profile.api_key.trim().to_string();
        let requested_id = profile.id.trim().to_string();

        let conn = self.connect()?;
        let mut current = self.cloud_ocr_settings_unmasked_private(&conn)?;
        let mut profiles = current.openai_profiles;
        let mut active_id = current.active_openai_profile_id;

        let profile_id = if requested_id.is_empty() {
            new_id()
        } else {
            if !profiles.iter().any(|p| p.id == requested_id) {
                return Err(AppError::not_found("接口配置不存在，请刷新后重试"));
            }
            requested_id.clone()
        };

        let slot = CredentialSlot::OpenAiOcrProfileKey {
            profile_id: profile_id.clone(),
        };
        let resolved_key = match resolve_secret_input(&raw_api_key) {
            ResolvedSecret::KeepExisting => {
                if requested_id.is_empty() {
                    String::new()
                } else {
                    self.credentials
                        .read_api_key(&slot)
                        .ok()
                        .flatten()
                        .unwrap_or_default()
                }
            }
            ResolvedSecret::Clear => String::new(),
            ResolvedSecret::Replace(val) => val.to_string(),
        };

        let name_trimmed = profile.name.trim();
        let cleaned = OpenaiOcrProfile {
            id: profile_id.clone(),
            name: if name_trimmed.is_empty() {
                model.clone()
            } else {
                name_trimmed.to_string()
            },
            base_url,
            model,
            has_api_key: !resolved_key.is_empty(),
            api_key: String::new(),
        };

        if let Some(existing) = profiles.iter_mut().find(|p| p.id == profile_id) {
            *existing = cleaned;
        } else {
            profiles.push(cleaned);
        }
        if active_id.is_empty() {
            active_id = profile_id.clone();
        }

        if resolved_key.is_empty() {
            self.credentials.delete_credential(&slot)?;
        } else {
            self.credentials.write_api_key(&slot, &resolved_key)?;
        }

        self.save_openai_ocr_prompts_with_conn(&conn, prompts)?;
        self.write_openai_ocr_profiles_with_conn(&conn, &profiles, &active_id)?;
        current.openai_profiles = profiles;
        let _ = current;
        self.settings_masked_with_conn(&conn)
    }

    pub fn set_openai_ocr_active_profile(
        &self,
        profile_id: String,
    ) -> Result<AppSettings, AppError> {
        let conn = self.connect()?;
        let current = self.cloud_ocr_settings_unmasked_private(&conn)?;
        if !current.openai_profiles.iter().any(|p| p.id == profile_id) {
            return Err(AppError::not_found("接口配置不存在，请刷新后重试"));
        }
        self.write_openai_ocr_profiles_with_conn(&conn, &current.openai_profiles, &profile_id)?;
        self.settings_masked_with_conn(&conn)
    }

    pub fn delete_openai_ocr_profile(&self, profile_id: String) -> Result<AppSettings, AppError> {
        let conn = self.connect()?;
        let mut profiles = self
            .cloud_ocr_settings_unmasked_private(&conn)?
            .openai_profiles;
        let Some(idx) = profiles.iter().position(|p| p.id == profile_id) else {
            return self.settings_masked_with_conn(&conn);
        };
        profiles.remove(idx);
        let stored_active = self
            .setting_value_with_conn(&conn, "openai_ocr_active_profile")?
            .or(self.setting_value_with_conn(&conn, "openai_ocr_active_profile_id")?)
            .unwrap_or_default();
        let active_id = if profiles.iter().any(|p| p.id == stored_active) {
            stored_active
        } else {
            profiles.first().map(|p| p.id.clone()).unwrap_or_default()
        };

        self.credentials
            .delete_credential(&CredentialSlot::OpenAiOcrProfileKey { profile_id })?;
        self.write_openai_ocr_profiles_with_conn(&conn, &profiles, &active_id)?;
        self.settings_masked_with_conn(&conn)
    }

    pub fn clear_openai_ocr_config(&self) -> Result<AppSettings, AppError> {
        let conn = self.connect()?;
        let profiles = self
            .cloud_ocr_settings_unmasked_private(&conn)?
            .openai_profiles;
        for profile in profiles {
            let _ = self
                .credentials
                .delete_credential(&CredentialSlot::OpenAiOcrProfileKey {
                    profile_id: profile.id,
                });
        }
        let _ = self
            .credentials
            .delete_credential(&CredentialSlot::OpenAiOcrProfileKey {
                profile_id: LEGACY_OPENAI_OCR_PROFILE_ID.to_string(),
            });
        conn.execute(
            "DELETE FROM settings WHERE key IN (
                'openai_ocr_profiles',
                'openai_ocr_active_profile',
                'openai_ocr_active_profile_id',
                'openai_ocr_base_url',
                'openai_ocr_model',
                'openai_api_key',
                'openai_ocr_prompts',
                'cloud_ocr_custom_prompts'
            )",
            [],
        )
        .map_err(|e| AppError::store(e.to_string()))?;
        self.settings_masked_with_conn(&conn)
    }

    /// 过渡期偏好桥接（Foundation Task 7）：仅当 `theme_preference` 缺失时校验并写入一次。
    pub fn import_theme_preference_once(&self, raw_theme: &str) -> Result<bool, AppError> {
        let cleaned = clean_theme_preference(raw_theme).map_err(AppError::invalid_input)?;
        let conn = self.connect()?;
        if self
            .setting_value_with_conn(&conn, "theme_preference")?
            .is_some()
        {
            return Ok(false);
        }
        self.upsert_setting_with_conn(&conn, "theme_preference", &cleaned)?;
        Ok(true)
    }

    pub fn theme_preference(&self) -> Result<Option<String>, AppError> {
        let conn = self.connect()?;
        self.setting_value_with_conn(&conn, "theme_preference")
    }

    /// 过渡期偏好桥接（Foundation Task 7）：仅当 `ocr_language_preference` 缺失时校验并写入一次。
    pub fn import_ocr_language_once(&self, raw_lang: &str) -> Result<bool, AppError> {
        let cleaned = clean_ocr_language_preference(raw_lang).map_err(AppError::invalid_input)?;
        let conn = self.connect()?;
        if self
            .setting_value_with_conn(&conn, "ocr_language_preference")?
            .is_some()
        {
            return Ok(false);
        }
        self.upsert_setting_with_conn(&conn, "ocr_language_preference", &cleaned)?;
        Ok(true)
    }

    pub fn ocr_language_preference(&self) -> Result<Option<String>, AppError> {
        let conn = self.connect()?;
        self.setting_value_with_conn(&conn, "ocr_language_preference")
    }

    // ------------------------------------------------------------------------
    // 剪贴板历史、搜索（历史优先 + 分类回退）、分类与快照
    // ------------------------------------------------------------------------

    pub fn snapshot(&self) -> Result<CoreSnapshot, AppError> {
        let conn = self.connect()?;
        let settings = self.settings_masked_with_conn(&conn)?;
        self.prune_expired_with_conn(&conn, settings.retention_days)?;
        let page = self.list_clips_page_with_conn(&conn, 0, CLIP_PAGE_SIZE, "", "all")?;
        let categories = self.list_categories_with_conn(&conn)?;
        let theme_preference = self.setting_value_with_conn(&conn, "theme_preference")?;
        let ocr_language_preference =
            self.setting_value_with_conn(&conn, "ocr_language_preference")?;
        Ok(CoreSnapshot {
            page,
            categories,
            settings,
            theme_preference,
            ocr_language_preference,
        })
    }

    pub fn insert_captured_item(
        &self,
        item: CapturedClipboardItem,
    ) -> Result<(ClipItem, usize, bool), AppError> {
        let conn = self.connect()?;
        let captured_at = now();

        let existing: Option<String> = conn
            .query_row(
                "SELECT id FROM clips WHERE content_hash = ?1",
                params![item.content_hash],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| AppError::store(e.to_string()))?;

        if let Some(id) = existing {
            conn.execute(
                "UPDATE clips SET last_captured_at = ?1 WHERE id = ?2",
                params![captured_at, id],
            )
            .map_err(|e| AppError::store(e.to_string()))?;
            let clip = self.get_clip_with_conn(&conn, &id)?;
            let total = self.clip_total_count_with_conn(&conn)?;
            return Ok((clip, total, false));
        }

        let text = if item.clip_type == "image" {
            if let Some(bytes) = item.image_bytes.as_deref() {
                self.save_image_bytes(&item.content_hash, bytes)?
            } else {
                item.text
            }
        } else {
            item.text
        };

        let clip = ClipItem {
            id: new_id(),
            clip_type: item.clip_type,
            content_hash: item.content_hash,
            display_name: item.display_name,
            preview_text: item.preview_text,
            text,
            source_app: None,
            last_captured_at: captured_at,
            favorite_count: 0,
            is_pinned: false,
        };

        conn.execute(
            "INSERT INTO clips (id, clip_type, content_hash, display_name, preview_text, text, source_app, last_captured_at, favorite_count, is_pinned)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                clip.id,
                clip.clip_type,
                clip.content_hash,
                clip.display_name,
                clip.preview_text,
                clip.text,
                clip.source_app,
                clip.last_captured_at,
                clip.favorite_count,
                clip.is_pinned
            ],
        )
        .map_err(|e| AppError::store(e.to_string()))?;

        let total = self.clip_total_count_with_conn(&conn)?;
        Ok((clip, total, true))
    }

    pub fn save_image_bytes(&self, content_hash: &str, bytes: &[u8]) -> Result<String, AppError> {
        fs::create_dir_all(&self.paths.image_dir)
            .map_err(|e| AppError::store(format!("创建图片目录失败：{e}")))?;
        let filename = format!("{}.png", safe_filename(content_hash));
        let path = self.paths.image_dir.join(&filename);
        if !path.exists() {
            fs::write(&path, bytes).map_err(|e| AppError::store(e.to_string()))?;
        }
        Ok(path.to_string_lossy().to_string())
    }

    pub fn list_clips_page(
        &self,
        offset: usize,
        limit: usize,
        search: &str,
        type_filter: &str,
    ) -> Result<ClipPage, AppError> {
        let conn = self.connect()?;
        self.list_clips_page_with_conn(&conn, offset, limit, search, type_filter)
    }

    pub fn search_with_fallback(
        &self,
        offset: usize,
        limit: usize,
        search: &str,
        type_filter: &str,
    ) -> Result<SearchResult, AppError> {
        let conn = self.connect()?;
        let counts = self.clip_page_counts_with_conn(&conn, search, type_filter)?;
        if counts.0 > 0 {
            let limit = limit.clamp(1, 100);
            let (clips, has_more) =
                self.query_clips_page_with_conn(&conn, offset, limit, search, type_filter)?;
            Ok(SearchResult::History {
                page: ClipPage {
                    clips,
                    has_more,
                    total_count: counts.0,
                    all_count: self.clip_total_count_with_conn(&conn)?,
                    text_count: counts.1,
                    image_count: counts.2,
                },
            })
        } else {
            let groups = self.search_all_category_items_with_conn(&conn, search, type_filter)?;
            Ok(SearchResult::CategoryHits { groups })
        }
    }

    pub fn get_item(
        &self,
        id: &str,
        collection: CollectionKind,
    ) -> Result<Option<ClipItem>, AppError> {
        let conn = self.connect()?;
        match collection {
            CollectionKind::History => conn
                .query_row(
                    "SELECT id, clip_type, content_hash, display_name, preview_text, text, source_app, last_captured_at, favorite_count, is_pinned
                     FROM clips WHERE id = ?1",
                    params![id],
                    map_clip,
                )
                .optional()
                .map_err(|e| AppError::store(e.to_string())),
            CollectionKind::Category => conn
                .query_row(
                    "SELECT id, clip_type, content_hash, display_name, preview_text, text, NULL, updated_at, 1, is_pinned
                     FROM category_items WHERE id = ?1",
                    params![id],
                    map_clip,
                )
                .optional()
                .map_err(|e| AppError::store(e.to_string())),
        }
    }

    pub fn update_clip_content(
        &self,
        id: &str,
        collection: CollectionKind,
        text: String,
    ) -> Result<ClipItem, AppError> {
        let conn = self.connect()?;
        let new_hash = hash_text(&text);
        let new_preview = preview(&text);
        let ts = now();
        match collection {
            CollectionKind::History => {
                let updated = conn
                    .execute(
                        "UPDATE clips SET content_hash = ?1, preview_text = ?2, text = ?3, last_captured_at = ?4 WHERE id = ?5",
                        params![new_hash, new_preview, text, ts, id],
                    )
                    .map_err(|e| AppError::store(e.to_string()))?;
                if updated == 0 {
                    return Err(AppError::not_found("未找到历史条目"));
                }
                self.get_clip_with_conn(&conn, id)
            }
            CollectionKind::Category => {
                let updated = conn
                    .execute(
                        "UPDATE category_items SET content_hash = ?1, preview_text = ?2, text = ?3, updated_at = ?4 WHERE id = ?5",
                        params![new_hash, new_preview, text, ts, id],
                    )
                    .map_err(|e| AppError::store(e.to_string()))?;
                if updated == 0 {
                    return Err(AppError::not_found("未找到分类条目"));
                }
                self.get_item(id, CollectionKind::Category)?
                    .ok_or_else(|| AppError::not_found("未找到分类条目"))
            }
        }
    }

    pub fn delete_clip(&self, id: &str) -> Result<bool, AppError> {
        let conn = self.connect()?;
        let row: Option<(String, String, String)> = conn
            .query_row(
                "SELECT clip_type, content_hash, text FROM clips WHERE id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| AppError::store(e.to_string()))?;
        let Some((clip_type, hash, _text)) = row else {
            return Ok(false);
        };
        conn.execute("DELETE FROM clips WHERE id = ?1", params![id])
            .map_err(|e| AppError::store(e.to_string()))?;
        // 仅当分类快照也无引用时才清理图片文件，确保删除历史不令分类快照失效。
        if clip_type == "image" && !image_hash_referenced(&conn, &hash)? {
            let file = self
                .paths
                .image_dir
                .join(format!("{}.png", safe_filename(&hash)));
            let _ = fs::remove_file(file);
        }
        Ok(true)
    }

    /// 删除指定分类中的已保存快照（并记录同步墓碑，仅当历史与其他分类均无引用时清理图片）。
    pub fn delete_category_item(&self, id: &str) -> Result<bool, AppError> {
        let conn = self.connect()?;
        let row: Option<(String, String)> = conn
            .query_row(
                "SELECT clip_type, content_hash FROM category_items WHERE id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|e| AppError::store(e.to_string()))?;
        let Some((clip_type, hash)) = row else {
            return Ok(false);
        };
        conn.execute("DELETE FROM category_items WHERE id = ?1", params![id])
            .map_err(|e| AppError::store(e.to_string()))?;
        let ts = now();
        conn.execute(
            "INSERT INTO sync_tombstones (entity, entity_id, created_at)
             VALUES ('category_item', ?1, ?2)
             ON CONFLICT(entity, entity_id) DO UPDATE SET created_at = excluded.created_at",
            params![id, ts],
        )
        .map_err(|e| AppError::store(e.to_string()))?;
        if clip_type == "image" && !image_hash_referenced(&conn, &hash)? {
            let file = self
                .paths
                .image_dir
                .join(format!("{}.png", safe_filename(&hash)));
            let _ = fs::remove_file(file);
        }
        Ok(true)
    }

    pub fn create_category(&self, name: String, color: String) -> Result<Category, AppError> {
        let name = clean_category_name(name).map_err(AppError::invalid_input)?;
        let conn = self.connect()?;
        let next_order: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(sort_order) + 1, 0) FROM categories",
                [],
                |row| row.get(0),
            )
            .map_err(|e| AppError::store(e.to_string()))?;
        let ts = now();
        let cat = Category {
            id: new_id(),
            name,
            color,
            sort_order: next_order,
            created_at: ts.clone(),
            updated_at: ts,
        };
        conn.execute(
            "INSERT INTO categories (id, name, color, sort_order, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                cat.id,
                cat.name,
                cat.color,
                cat.sort_order,
                cat.created_at,
                cat.updated_at
            ],
        )
        .map_err(|e| AppError::store(e.to_string()))?;
        Ok(cat)
    }

    pub fn list_categories(&self) -> Result<Vec<Category>, AppError> {
        let conn = self.connect()?;
        self.list_categories_with_conn(&conn)
    }

    pub fn list_category_items(&self, category_id: &str) -> Result<Vec<CategoryItem>, AppError> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, category_id, clip_snapshot_id, clip_type, content_hash, display_name,
                        preview_text, text, sort_order, created_at, updated_at, sync_state, is_pinned
                 FROM category_items
                 WHERE category_id = ?1
                 ORDER BY is_pinned DESC, sort_order ASC, updated_at DESC",
            )
            .map_err(|e| AppError::store(e.to_string()))?;
        let rows = stmt
            .query_map(params![category_id], map_category_item)
            .map_err(|e| AppError::store(e.to_string()))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| AppError::store(e.to_string()))
    }

    /// 将历史片段存为独立分类快照，确保后续删除/过期清理历史不会丢失分类条目。
    pub fn save_clip_to_category(
        &self,
        clip_id: &str,
        category_id: &str,
    ) -> Result<CategoryItem, AppError> {
        let conn = self.connect()?;
        let clip = self.get_clip_with_conn(&conn, clip_id)?;
        let ts = now();
        let id = new_id();
        let sort_order: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(sort_order) + 1, 0) FROM category_items WHERE category_id = ?1",
                params![category_id],
                |row| row.get(0),
            )
            .map_err(|e| AppError::store(e.to_string()))?;
        let display_name =
            clean_display_name(clip.display_name).map_err(AppError::invalid_input)?;

        conn.execute(
            "INSERT INTO category_items (
                id, category_id, clip_snapshot_id, clip_type, content_hash, display_name,
                preview_text, text, sort_order, created_at, updated_at, sync_state, is_pinned
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10, 'local', 0)
             ON CONFLICT(category_id, content_hash) DO UPDATE SET
                preview_text = excluded.preview_text,
                text = excluded.text,
                updated_at = excluded.updated_at",
            params![
                id,
                category_id,
                clip.id,
                clip.clip_type,
                clip.content_hash,
                display_name,
                clip.preview_text,
                clip.text,
                sort_order,
                ts,
            ],
        )
        .map_err(|e| AppError::store(e.to_string()))?;

        conn.query_row(
            "SELECT id, category_id, clip_snapshot_id, clip_type, content_hash, display_name,
                    preview_text, text, sort_order, created_at, updated_at, sync_state, is_pinned
             FROM category_items
             WHERE category_id = ?1 AND content_hash = ?2",
            params![category_id, clip.content_hash],
            map_category_item,
        )
        .map_err(|e| AppError::store(e.to_string()))
    }

    pub fn list_paired_devices(&self) -> Result<Vec<PairedDevice>, AppError> {
        let conn = self.connect()?;
        let mut stmt = conn
            .prepare(
                "SELECT node_id, device_name, relay_url, direct_addrs, auto_sync_mode,
                        recv_auto_sync_mode, added_at, last_seen_at, revoked_at
                 FROM paired_devices
                 ORDER BY added_at ASC",
            )
            .map_err(|e| AppError::store(e.to_string()))?;
        let rows = stmt
            .query_map([], |row| {
                let addrs_json: String = row.get(3)?;
                let auto_mode: String = row.get(4)?;
                let recv_mode: String = row.get(5)?;
                Ok(PairedDevice {
                    node_id: row.get(0)?,
                    device_name: row.get(1)?,
                    relay_url: row.get(2)?,
                    direct_addrs: serde_json::from_str(&addrs_json).unwrap_or_default(),
                    auto_sync_mode: AutoSyncMode::from_db_str(&auto_mode),
                    recv_auto_sync_mode: AutoSyncMode::from_db_str(&recv_mode),
                    added_at: row.get(6)?,
                    last_seen_at: row.get(7)?,
                    revoked_at: row.get(8)?,
                })
            })
            .map_err(|e| AppError::store(e.to_string()))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| AppError::store(e.to_string()))
    }

    // ------------------------------------------------------------------------
    // 内部 SQL 辅助
    // ------------------------------------------------------------------------

    pub fn get_clip_with_conn(&self, conn: &Connection, id: &str) -> Result<ClipItem, AppError> {
        conn.query_row(
            "SELECT id, clip_type, content_hash, display_name, preview_text, text, source_app, last_captured_at, favorite_count, is_pinned
             FROM clips WHERE id = ?1",
            params![id],
            map_clip,
        )
        .optional()
        .map_err(|e| AppError::store(e.to_string()))?
        .ok_or_else(|| AppError::not_found("未找到历史条目"))
    }

    fn clip_total_count_with_conn(&self, conn: &Connection) -> Result<usize, AppError> {
        conn.query_row("SELECT COUNT(*) FROM clips", [], |row| row.get::<_, i64>(0))
            .map(|c| c as usize)
            .map_err(|e| AppError::store(e.to_string()))
    }

    fn list_categories_with_conn(&self, conn: &Connection) -> Result<Vec<Category>, AppError> {
        let mut stmt = conn
            .prepare(
                "SELECT id, name, color, sort_order, created_at, updated_at
                 FROM categories
                 ORDER BY sort_order ASC, created_at ASC",
            )
            .map_err(|e| AppError::store(e.to_string()))?;
        let rows = stmt
            .query_map([], map_category)
            .map_err(|e| AppError::store(e.to_string()))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| AppError::store(e.to_string()))
    }

    fn prune_expired_with_conn(
        &self,
        conn: &Connection,
        retention_days: i64,
    ) -> Result<(), AppError> {
        let cutoff = (Utc::now() - ChronoDuration::days(retention_days))
            .to_rfc3339_opts(SecondsFormat::Secs, true);
        let expired_hashes: Vec<String> = {
            let mut stmt = conn
                .prepare(
                    "SELECT content_hash FROM clips
                     WHERE is_pinned = 0 AND last_captured_at < ?1 AND clip_type = 'image'",
                )
                .map_err(|e| AppError::store(e.to_string()))?;
            let rows = stmt
                .query_map(params![cutoff], |row| row.get::<_, String>(0))
                .map_err(|e| AppError::store(e.to_string()))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| AppError::store(e.to_string()))?
        };
        conn.execute(
            "DELETE FROM clips WHERE is_pinned = 0 AND last_captured_at < ?1",
            params![cutoff],
        )
        .map_err(|e| AppError::store(e.to_string()))?;
        for hash in expired_hashes {
            if !image_hash_referenced(conn, &hash)? {
                let file = self
                    .paths
                    .image_dir
                    .join(format!("{}.png", safe_filename(&hash)));
                let _ = fs::remove_file(file);
            }
        }
        Ok(())
    }

    fn list_clips_page_with_conn(
        &self,
        conn: &Connection,
        offset: usize,
        limit: usize,
        search: &str,
        type_filter: &str,
    ) -> Result<ClipPage, AppError> {
        let limit = limit.clamp(1, 100);
        let counts = self.clip_page_counts_with_conn(conn, search, type_filter)?;
        let all_count = self.clip_total_count_with_conn(conn)?;
        let (clips, has_more) =
            self.query_clips_page_with_conn(conn, offset, limit, search, type_filter)?;
        Ok(ClipPage {
            clips,
            has_more,
            total_count: counts.0,
            all_count,
            text_count: counts.1,
            image_count: counts.2,
        })
    }

    fn clip_page_counts_with_conn(
        &self,
        conn: &Connection,
        search: &str,
        type_filter: &str,
    ) -> Result<(usize, usize, usize), AppError> {
        let query = search.trim().to_lowercase();
        let pattern = format!("%{query}%");
        let type_filter = clean_clip_type_filter(type_filter);

        if let Some(phrase) = fts_match_phrase(&query) {
            let fts_counts = conn.query_row(
                "SELECT COALESCE(SUM(CASE WHEN (?3 = 'all'
                            OR (?3 = 'image' AND clip_type = 'image')
                            OR (?3 = 'text' AND clip_type != 'image'))
                        THEN 1 ELSE 0 END), 0),
                        COALESCE(SUM(CASE WHEN clip_type != 'image' THEN 1 ELSE 0 END), 0),
                        COALESCE(SUM(CASE WHEN clip_type = 'image' THEN 1 ELSE 0 END), 0)
                 FROM clips
                 WHERE (clips.rowid IN (SELECT rowid FROM clips_fts WHERE clips_fts MATCH ?1)
                    OR lower(clip_type) LIKE ?2
                    OR (clip_type = 'image' AND '图片 image' LIKE ?2))",
                params![phrase, pattern, type_filter],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)? as usize,
                        row.get::<_, i64>(1)? as usize,
                        row.get::<_, i64>(2)? as usize,
                    ))
                },
            );
            if let Ok(counts) = fts_counts {
                return Ok(counts);
            }
        }

        conn.query_row(
            "SELECT COALESCE(SUM(CASE WHEN (?3 = 'all'
                        OR (?3 = 'image' AND clip_type = 'image')
                        OR (?3 = 'text' AND clip_type != 'image'))
                    THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN clip_type != 'image' THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN clip_type = 'image' THEN 1 ELSE 0 END), 0)
             FROM clips
             WHERE (?1 = ''
                OR lower(COALESCE(display_name, '')) LIKE ?2
                OR lower(preview_text) LIKE ?2
                OR lower(clip_type) LIKE ?2
                OR (clip_type != 'image' AND lower(text) LIKE ?2)
                OR (clip_type = 'image' AND '图片 image' LIKE ?2))",
            params![query, pattern, type_filter],
            |row| {
                Ok((
                    row.get::<_, i64>(0)? as usize,
                    row.get::<_, i64>(1)? as usize,
                    row.get::<_, i64>(2)? as usize,
                ))
            },
        )
        .map_err(|e| AppError::store(e.to_string()))
    }

    fn query_clips_page_with_conn(
        &self,
        conn: &Connection,
        offset: usize,
        limit: usize,
        search: &str,
        type_filter: &str,
    ) -> Result<(Vec<ClipItem>, bool), AppError> {
        let query = search.trim().to_lowercase();
        let pattern = format!("%{query}%");
        let type_filter = clean_clip_type_filter(type_filter);

        if let Some(phrase) = fts_match_phrase(&query) {
            let mut stmt = conn
                .prepare(
                    "SELECT id, clip_type, content_hash, display_name, preview_text, text, source_app, last_captured_at, favorite_count, is_pinned
                     FROM clips
                     WHERE (clips.rowid IN (SELECT rowid FROM clips_fts WHERE clips_fts MATCH ?1)
                        OR lower(clip_type) LIKE ?2
                        OR (clip_type = 'image' AND '图片 image' LIKE ?2))
                       AND (?3 = 'all'
                        OR (?3 = 'image' AND clip_type = 'image')
                        OR (?3 = 'text' AND clip_type != 'image'))
                     ORDER BY last_captured_at DESC, id DESC LIMIT ?4 OFFSET ?5",
                )
                .map_err(|e| AppError::store(e.to_string()))?;
            if let Ok(rows) = stmt.query_map(
                params![
                    phrase,
                    pattern,
                    type_filter,
                    (limit + 1) as i64,
                    offset as i64
                ],
                map_clip,
            ) {
                if let Ok(mut clips) = rows.collect::<rusqlite::Result<Vec<_>>>() {
                    let has_more = clips.len() > limit;
                    if has_more {
                        clips.truncate(limit);
                    }
                    return Ok((clips, has_more));
                }
            };
        }

        let mut stmt = conn
            .prepare(
                "SELECT id, clip_type, content_hash, display_name, preview_text, text, source_app, last_captured_at, favorite_count, is_pinned
                 FROM clips
                 WHERE (?3 = ''
                    OR lower(COALESCE(display_name, '')) LIKE ?4
                    OR lower(preview_text) LIKE ?4
                    OR lower(clip_type) LIKE ?4
                    OR (clip_type != 'image' AND lower(text) LIKE ?4)
                    OR (clip_type = 'image' AND '图片 image' LIKE ?4))
                   AND (?5 = 'all'
                    OR (?5 = 'image' AND clip_type = 'image')
                    OR (?5 = 'text' AND clip_type != 'image'))
                 ORDER BY last_captured_at DESC, id DESC LIMIT ?1 OFFSET ?2",
            )
            .map_err(|e| AppError::store(e.to_string()))?;

        let rows = stmt
            .query_map(
                params![
                    (limit + 1) as i64,
                    offset as i64,
                    query,
                    pattern,
                    type_filter
                ],
                map_clip,
            )
            .map_err(|e| AppError::store(e.to_string()))?;
        let mut clips = rows
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| AppError::store(e.to_string()))?;
        let has_more = clips.len() > limit;
        if has_more {
            clips.truncate(limit);
        }
        Ok((clips, has_more))
    }

    fn search_all_category_items_with_conn(
        &self,
        conn: &Connection,
        search: &str,
        type_filter: &str,
    ) -> Result<Vec<CategoryHitGroup>, AppError> {
        let query = search.trim().to_lowercase();
        let pattern = format!("%{query}%");
        let type_filter = clean_clip_type_filter(type_filter);
        let categories = self.list_categories_with_conn(conn)?;

        let mut groups = Vec::new();
        for category in categories {
            let mut stmt = conn
                .prepare(
                    "SELECT id, category_id, clip_snapshot_id, clip_type, content_hash, display_name,
                            preview_text, text, sort_order, created_at, updated_at, sync_state, is_pinned
                     FROM category_items
                     WHERE category_id = ?1
                       AND (?2 = ''
                        OR lower(COALESCE(display_name, '')) LIKE ?3
                        OR lower(preview_text) LIKE ?3
                        OR lower(clip_type) LIKE ?3
                        OR (clip_type != 'image' AND lower(text) LIKE ?3)
                        OR (clip_type = 'image' AND '图片 image' LIKE ?3))
                       AND (?4 = 'all'
                        OR (?4 = 'image' AND clip_type = 'image')
                        OR (?4 = 'text' AND clip_type != 'image'))
                     ORDER BY is_pinned DESC, sort_order ASC, updated_at DESC",
                )
                .map_err(|e| AppError::store(e.to_string()))?;
            let rows = stmt
                .query_map(
                    params![category.id, query, pattern, type_filter],
                    map_category_item,
                )
                .map_err(|e| AppError::store(e.to_string()))?;
            let items = rows
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| AppError::store(e.to_string()))?;
            if !items.is_empty() {
                groups.push(CategoryHitGroup { category, items });
            }
        }
        Ok(groups)
    }
}

fn fts_match_phrase(query: &str) -> Option<String> {
    if query.chars().count() < 3 {
        return None;
    }
    let escaped = query.replace('"', "\"\"");
    Some(format!("\"{escaped}\""))
}

fn mask_app_settings_secrets(settings: &mut AppSettings) {
    if !settings.cloud.api_key.trim().is_empty() {
        settings.cloud.api_key = MASKED_SECRET_SENTINEL.to_string();
    }
    if !settings.cloud_ocr.openai_api_key.trim().is_empty() {
        settings.cloud_ocr.openai_api_key = MASKED_SECRET_SENTINEL.to_string();
    }
    for profile in &mut settings.cloud_ocr.openai_profiles {
        if !profile.api_key.trim().is_empty() {
            profile.api_key = MASKED_SECRET_SENTINEL.to_string();
            profile.has_api_key = true;
        }
    }
}

fn image_hash_referenced(conn: &Connection, hash: &str) -> Result<bool, AppError> {
    let in_clips: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM clips WHERE clip_type = 'image' AND content_hash = ?1",
            params![hash],
            |row| row.get(0),
        )
        .map_err(|e| AppError::store(e.to_string()))?;
    if in_clips > 0 {
        return Ok(true);
    }
    let in_cats: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM category_items WHERE clip_type = 'image' AND content_hash = ?1",
            params![hash],
            |row| row.get(0),
        )
        .map_err(|e| AppError::store(e.to_string()))?;
    Ok(in_cats > 0)
}

fn add_column_if_missing(
    conn: &Connection,
    table: &str,
    column: &str,
    definition: &str,
) -> Result<(), AppError> {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .map_err(|e| AppError::store(e.to_string()))?;
    let columns = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| AppError::store(e.to_string()))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|e| AppError::store(e.to_string()))?;
    if !columns.iter().any(|name| name == column) {
        conn.execute(
            &format!("ALTER TABLE {table} ADD COLUMN {column} {definition}"),
            [],
        )
        .map_err(|e| AppError::store(e.to_string()))?;
    }
    Ok(())
}

fn materialize_auto_push_master_for_upgrades(conn: &Connection) -> Result<(), AppError> {
    let marker_present: bool = conn
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM settings WHERE key = '_recv_gate_materialized')",
            [],
            |row| row.get(0),
        )
        .map_err(|e| AppError::store(e.to_string()))?;
    if marker_present {
        return Ok(());
    }
    conn.execute(
        "INSERT INTO settings (key, value)
         SELECT 'sync_auto_push_master', 'true'
         WHERE NOT EXISTS (SELECT 1 FROM settings WHERE key = 'sync_auto_push_master')
           AND EXISTS (SELECT 1 FROM paired_devices LIMIT 1)",
        [],
    )
    .map_err(|e| AppError::store(e.to_string()))?;
    conn.execute(
        "INSERT OR IGNORE INTO settings (key, value) VALUES ('_recv_gate_materialized', '1')",
        [],
    )
    .map_err(|e| AppError::store(e.to_string()))?;
    Ok(())
}

fn normalize_timestamp_columns(conn: &Connection) -> Result<(), AppError> {
    for (table, column) in [
        ("clips", "last_captured_at"),
        ("categories", "created_at"),
        ("categories", "updated_at"),
        ("category_items", "created_at"),
        ("category_items", "updated_at"),
    ] {
        conn.execute(
            &format!(
                "UPDATE {table} SET {column} = strftime('%Y-%m-%dT%H:%M:%SZ', {column})
                 WHERE {column} IS NOT NULL
                   AND {column} != ''
                   AND {column} NOT GLOB '____-__-__T__:__:__Z'
                   AND strftime('%Y-%m-%dT%H:%M:%SZ', {column}) IS NOT NULL"
            ),
            [],
        )
        .map_err(|e| AppError::store(e.to_string()))?;
    }
    Ok(())
}

fn setup_clips_fts(conn: &Connection) -> Result<(), AppError> {
    conn.execute_batch(
        "CREATE VIRTUAL TABLE IF NOT EXISTS clips_fts USING fts5(
            display_name, preview_text, text,
            content='clips', content_rowid='rowid',
            tokenize='trigram'
        );
        CREATE TRIGGER IF NOT EXISTS clips_fts_ai AFTER INSERT ON clips BEGIN
            INSERT INTO clips_fts(rowid, display_name, preview_text, text)
            VALUES (new.rowid, COALESCE(new.display_name, ''), new.preview_text,
                    CASE WHEN new.clip_type != 'image' THEN new.text ELSE '' END);
        END;
        CREATE TRIGGER IF NOT EXISTS clips_fts_ad AFTER DELETE ON clips BEGIN
            INSERT INTO clips_fts(clips_fts, rowid, display_name, preview_text, text)
            VALUES ('delete', old.rowid, COALESCE(old.display_name, ''), old.preview_text,
                    CASE WHEN old.clip_type != 'image' THEN old.text ELSE '' END);
        END;
        CREATE TRIGGER IF NOT EXISTS clips_fts_au
        AFTER UPDATE OF display_name, preview_text, text, clip_type ON clips BEGIN
            INSERT INTO clips_fts(clips_fts, rowid, display_name, preview_text, text)
            VALUES ('delete', old.rowid, COALESCE(old.display_name, ''), old.preview_text,
                    CASE WHEN old.clip_type != 'image' THEN old.text ELSE '' END);
            INSERT INTO clips_fts(rowid, display_name, preview_text, text)
            VALUES (new.rowid, COALESCE(new.display_name, ''), new.preview_text,
                    CASE WHEN new.clip_type != 'image' THEN new.text ELSE '' END);
        END;",
    )
    .map_err(|e| AppError::store(e.to_string()))?;

    let populated: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'migrated_clips_fts'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| AppError::store(e.to_string()))?;
    if populated.as_deref() != Some("1") {
        conn.execute(
            "INSERT INTO clips_fts(rowid, display_name, preview_text, text)
             SELECT rowid, COALESCE(display_name, ''), preview_text,
                    CASE WHEN clip_type != 'image' THEN text ELSE '' END
             FROM clips",
            [],
        )
        .map_err(|e| AppError::store(e.to_string()))?;
        conn.execute(
            "INSERT INTO settings (key, value) VALUES ('migrated_clips_fts', '1')
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [],
        )
        .map_err(|e| AppError::store(e.to_string()))?;
    }
    Ok(())
}

fn map_clip(row: &rusqlite::Row<'_>) -> rusqlite::Result<ClipItem> {
    Ok(ClipItem {
        id: row.get(0)?,
        clip_type: row.get(1)?,
        content_hash: row.get(2)?,
        display_name: row.get(3)?,
        preview_text: row.get(4)?,
        text: row.get(5)?,
        source_app: row.get(6)?,
        last_captured_at: row.get(7)?,
        favorite_count: row.get(8)?,
        is_pinned: row.get::<_, i64>(9)? != 0,
    })
}

pub(super) fn map_category(row: &rusqlite::Row<'_>) -> rusqlite::Result<Category> {
    Ok(Category {
        id: row.get(0)?,
        name: row.get(1)?,
        color: row.get(2)?,
        sort_order: row.get(3)?,
        created_at: row.get(4)?,
        updated_at: row.get(5)?,
    })
}

pub(super) fn map_category_item(row: &rusqlite::Row<'_>) -> rusqlite::Result<CategoryItem> {
    Ok(CategoryItem {
        id: row.get(0)?,
        category_id: row.get(1)?,
        clip_snapshot_id: row.get(2)?,
        clip_type: row.get(3)?,
        content_hash: row.get(4)?,
        display_name: row.get(5)?,
        preview_text: row.get(6)?,
        text: row.get(7)?,
        sort_order: row.get(8)?,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
        sync_state: row.get(11)?,
        is_pinned: row.get::<_, i64>(12)? != 0,
    })
}

#[cfg(test)]
mod authorizer_tests {
    use std::sync::{Arc, Mutex};

    use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
    use tempfile::TempDir;

    use super::*;
    use crate::credentials::InMemoryCredentialStore;

    #[test]
    fn legacy_action_tables_are_never_referenced_by_any_sql_statement_on_open() {
        let dir = TempDir::new().unwrap();
        let db_path = dir.path().join("legacy.sqlite3");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE automations (id TEXT PRIMARY KEY, name TEXT NOT NULL);
                 CREATE TABLE automation_runs (id TEXT PRIMARY KEY, status TEXT NOT NULL);
                 INSERT INTO automations VALUES ('a1', 'Legacy');
                 INSERT INTO automation_runs VALUES ('r1', 'running');",
            )
            .unwrap();
        }

        let touched = Arc::new(Mutex::new(Vec::<String>::new()));
        let touched_clone = Arc::clone(&touched);
        let _guard = with_connection_probe(move |conn| {
            let log = Arc::clone(&touched_clone);
            conn.authorizer(Some(move |ctx: AuthContext<'_>| {
                let table = match ctx.action {
                    AuthAction::Insert { table_name }
                    | AuthAction::Update { table_name, .. }
                    | AuthAction::Delete { table_name }
                    | AuthAction::Read { table_name, .. }
                    | AuthAction::CreateTable { table_name }
                    | AuthAction::DropTable { table_name }
                    | AuthAction::AlterTable { table_name, .. }
                    | AuthAction::CreateIndex { table_name, .. }
                    | AuthAction::DropIndex { table_name, .. } => Some(table_name),
                    _ => None,
                };
                if let Some(name) = table {
                    if name == "automations" || name == "automation_runs" {
                        log.lock().unwrap().push(format!("{:?}:{name}", ctx.action));
                    }
                }
                Authorization::Allow
            }));
        });

        let creds = Arc::new(InMemoryCredentialStore::new());
        let paths = StorePaths::new(db_path, dir.path().join("clip-images"));
        let _store = Store::open(paths, creds).unwrap();

        assert!(
            touched.lock().unwrap().is_empty(),
            "Store::open 不得向 automations/automation_runs 发出任何 SQL：{:?}",
            *touched.lock().unwrap()
        );
    }
}

#[cfg(test)]
mod settings_and_category_tests {
    use std::sync::Arc;

    use tempfile::TempDir;

    use super::*;
    use crate::credentials::InMemoryCredentialStore;
    use crate::util::hash_text;

    fn open_temp_store() -> (TempDir, Store, Arc<InMemoryCredentialStore>) {
        let dir = TempDir::new().unwrap();
        let creds = Arc::new(InMemoryCredentialStore::new());
        let paths = StorePaths::new(
            dir.path().join("ipaste.sqlite3"),
            dir.path().join("clip-images"),
        );
        let creds_dyn: Arc<dyn CredentialStore> = Arc::clone(&creds) as Arc<dyn CredentialStore>;
        let store = Store::open(paths, creds_dyn).unwrap();
        (dir, store, creds)
    }

    #[test]
    fn delete_category_item_removes_row_and_writes_tombstone() {
        let (_dir, store, _creds) = open_temp_store();
        let body = "saved snippet body";
        let (clip, _, _) = store
            .insert_captured_item(CapturedClipboardItem {
                clip_type: "text".into(),
                content_hash: hash_text(body),
                preview_text: body.into(),
                text: body.into(),
                image_bytes: None,
                display_name: None,
            })
            .unwrap();
        let cat = store
            .create_category("常用".into(), "#0F766E".into())
            .unwrap();
        let saved = store.save_clip_to_category(&clip.id, &cat.id).unwrap();

        assert!(store.delete_category_item(&saved.id).unwrap());
        assert!(!store.delete_category_item(&saved.id).unwrap());
        assert!(store.list_category_items(&cat.id).unwrap().is_empty());

        let conn = store.connect().unwrap();
        let tombstone_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sync_tombstones WHERE entity = 'category_item' AND entity_id = ?1",
                params![saved.id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(tombstone_count, 1);
    }

    #[test]
    fn custom_retention_days_and_append_copy_timeout_persist() {
        let (_dir, store, _creds) = open_temp_store();
        let updated = store
            .apply_settings_patch(SettingsPatch {
                retention_days: Some(14),
                append_copy_timeout_minutes: Some(45),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(updated.retention_days, 14);
        assert_eq!(updated.append_copy_timeout_minutes, 45);

        let reloaded = store.settings().unwrap();
        assert_eq!(reloaded.retention_days, 14);
        assert_eq!(reloaded.append_copy_timeout_minutes, 45);

        assert!(store
            .apply_settings_patch(SettingsPatch {
                retention_days: Some(0),
                ..Default::default()
            })
            .is_err());
        assert!(store
            .apply_settings_patch(SettingsPatch {
                retention_days: Some(3651),
                ..Default::default()
            })
            .is_err());
        assert!(store
            .apply_settings_patch(SettingsPatch {
                append_copy_timeout_minutes: Some(1441),
                ..Default::default()
            })
            .is_err());
    }

    #[test]
    fn legacy_openai_ocr_profiles_and_crud_preserve_masking() {
        let (_dir, store, creds) = open_temp_store();
        let conn = store.connect().unwrap();
        let legacy_profiles = serde_json::json!([
            {
                "id": "legacy-p1",
                "name": "Legacy Endpoint",
                "baseUrl": "https://legacy.example.invalid/v1",
                "model": "gpt-4o-mini"
            }
        ])
        .to_string();
        let legacy_prompts = serde_json::json!([
            { "role": "system", "content": "sys" },
            { "role": "user", "content": "Extract {recognition_language}" }
        ])
        .to_string();
        store
            .upsert_setting_with_conn(&conn, "openai_ocr_profiles", &legacy_profiles)
            .unwrap();
        store
            .upsert_setting_with_conn(&conn, "openai_ocr_active_profile", "legacy-p1")
            .unwrap();
        store
            .upsert_setting_with_conn(&conn, "openai_ocr_prompts", &legacy_prompts)
            .unwrap();
        creds
            .write_api_key(
                &CredentialSlot::OpenAiOcrProfileKey {
                    profile_id: "legacy-p1".into(),
                },
                "sk-legacy-secret",
            )
            .unwrap();

        let loaded = store.settings().unwrap();
        assert_eq!(loaded.cloud_ocr.openai_profiles.len(), 1);
        assert_eq!(loaded.cloud_ocr.active_openai_profile_id, "legacy-p1");
        assert_eq!(
            loaded.cloud_ocr.openai_profiles[0].api_key,
            MASKED_SECRET_SENTINEL
        );
        assert!(loaded.cloud_ocr.openai_profiles[0].has_api_key);
        assert_eq!(loaded.cloud_ocr.custom_prompts.len(), 2);

        // 新增含密钥配置：返回设置绝不泄露明文密钥
        let added = store
            .save_openai_ocr_profile(
                OpenaiOcrProfile {
                    id: String::new(),
                    name: "New Profile".into(),
                    base_url: "https://new.example.invalid/v1/".into(),
                    model: "vision-model".into(),
                    api_key: "sk-new-plain-123".into(),
                    has_api_key: false,
                },
                None,
            )
            .unwrap();
        assert_eq!(added.cloud_ocr.openai_profiles.len(), 2);
        let new_id = added.cloud_ocr.openai_profiles[1].id.clone();
        assert_eq!(
            added.cloud_ocr.openai_profiles[1].base_url,
            "https://new.example.invalid/v1"
        );
        assert_eq!(
            added.cloud_ocr.openai_profiles[1].api_key,
            MASKED_SECRET_SENTINEL
        );
        assert!(added.cloud_ocr.openai_profiles[1].has_api_key);
        assert_eq!(
            creds
                .read_api_key(&CredentialSlot::OpenAiOcrProfileKey {
                    profile_id: new_id.clone()
                })
                .unwrap()
                .as_deref(),
            Some("sk-new-plain-123")
        );

        // 编辑时传脱敏哨兵应保留原密钥
        let kept = store
            .save_openai_ocr_profile(
                OpenaiOcrProfile {
                    id: new_id.clone(),
                    name: "New Profile Renamed".into(),
                    base_url: "https://new.example.invalid/v1".into(),
                    model: "vision-model".into(),
                    api_key: MASKED_SECRET_SENTINEL.into(),
                    has_api_key: true,
                },
                None,
            )
            .unwrap();
        assert_eq!(
            kept.cloud_ocr.openai_profiles[1].name,
            "New Profile Renamed"
        );
        assert_eq!(
            creds
                .read_api_key(&CredentialSlot::OpenAiOcrProfileKey {
                    profile_id: new_id.clone()
                })
                .unwrap()
                .as_deref(),
            Some("sk-new-plain-123")
        );

        // 编辑时替换新密钥
        let replaced = store
            .save_openai_ocr_profile(
                OpenaiOcrProfile {
                    id: new_id.clone(),
                    name: "New Profile Renamed".into(),
                    base_url: "https://new.example.invalid/v1".into(),
                    model: "vision-model".into(),
                    api_key: "sk-replaced-456".into(),
                    has_api_key: true,
                },
                None,
            )
            .unwrap();
        assert_eq!(
            replaced.cloud_ocr.openai_profiles[1].api_key,
            MASKED_SECRET_SENTINEL
        );
        assert_eq!(
            creds
                .read_api_key(&CredentialSlot::OpenAiOcrProfileKey {
                    profile_id: new_id.clone()
                })
                .unwrap()
                .as_deref(),
            Some("sk-replaced-456")
        );

        // 切换主接口与删除配置
        let activated = store.set_openai_ocr_active_profile(new_id.clone()).unwrap();
        assert_eq!(activated.cloud_ocr.active_openai_profile_id, new_id);

        let after_del = store.delete_openai_ocr_profile(new_id.clone()).unwrap();
        assert_eq!(after_del.cloud_ocr.openai_profiles.len(), 1);
        assert_eq!(after_del.cloud_ocr.active_openai_profile_id, "legacy-p1");
        assert!(creds
            .read_api_key(&CredentialSlot::OpenAiOcrProfileKey { profile_id: new_id })
            .unwrap()
            .is_none());

        // 清空全部配置与密钥槽位
        let cleared = store.clear_openai_ocr_config().unwrap();
        assert!(cleared.cloud_ocr.openai_profiles.is_empty());
        assert!(!cleared.cloud_ocr.configured);
        assert!(creds
            .read_api_key(&CredentialSlot::OpenAiOcrProfileKey {
                profile_id: "legacy-p1".into()
            })
            .unwrap()
            .is_none());
    }

    #[test]
    fn save_openai_ocr_prompts_persists_multiline_and_normalizes_role() {
        let (_dir, store, _creds) = open_temp_store();

        let saved = store
            .save_openai_ocr_prompts(vec![
                CloudOcrPromptMessage {
                    role: " SYSTEM ".into(),
                    content: "Line 1: Extract strictly.\nLine 2: Keep line breaks.".into(),
                },
                CloudOcrPromptMessage {
                    role: "assistant".into(),
                    content: "  Language: {recognition_language}\nOutput plain text.  ".into(),
                },
                CloudOcrPromptMessage {
                    role: "user".into(),
                    content: "   \n  ".into(),
                },
            ])
            .unwrap();

        assert_eq!(saved.cloud_ocr.custom_prompts.len(), 2);
        assert_eq!(saved.cloud_ocr.custom_prompts[0].role, "system");
        assert_eq!(
            saved.cloud_ocr.custom_prompts[0].content,
            "Line 1: Extract strictly.\nLine 2: Keep line breaks."
        );
        assert_eq!(saved.cloud_ocr.custom_prompts[1].role, "user");
        assert_eq!(
            saved.cloud_ocr.custom_prompts[1].content,
            "Language: {recognition_language}\nOutput plain text."
        );

        let reloaded = store.settings().unwrap();
        assert_eq!(
            reloaded.cloud_ocr.custom_prompts,
            saved.cloud_ocr.custom_prompts
        );
    }

    #[test]
    fn list_clips_page_same_second_timestamps_is_deterministic_without_duplicates() {
        let (_dir, store, _creds) = open_temp_store();
        for i in 0..50 {
            let text = format!("same-second-clip-{i:02}");
            store
                .insert_captured_item(CapturedClipboardItem {
                    clip_type: "text".into(),
                    content_hash: hash_text(&text),
                    preview_text: text.clone(),
                    text,
                    image_bytes: None,
                    display_name: None,
                })
                .unwrap();
        }
        // 强制全部 50 条处于同一秒，验证 id DESC 决胜键下跨页无重复与漏项
        store
            .connect()
            .unwrap()
            .execute(
                "UPDATE clips SET last_captured_at = '2026-12-20T00:00:00Z'",
                [],
            )
            .unwrap();

        let p1 = store.list_clips_page(0, 20, "", "all").unwrap();
        let p2 = store.list_clips_page(20, 20, "", "all").unwrap();
        let p3 = store.list_clips_page(40, 20, "", "all").unwrap();

        assert_eq!(p1.clips.len(), 20);
        assert!(p1.has_more);
        assert_eq!(p2.clips.len(), 20);
        assert!(p2.has_more);
        assert_eq!(p3.clips.len(), 10);
        assert!(!p3.has_more);

        let ids: std::collections::HashSet<String> = p1
            .clips
            .into_iter()
            .chain(p2.clips)
            .chain(p3.clips)
            .map(|c| c.id)
            .collect();
        assert_eq!(ids.len(), 50);
    }
}
