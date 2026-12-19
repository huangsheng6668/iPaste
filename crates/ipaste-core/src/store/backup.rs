//! 旧格式无损 SQLite 一致性备份、只读完整性校验与隔离恢复（Foundation Task 7）。
//!
//! 关键安全保证：
//! - 备份使用 SQLite 官方 `backup::Backup` API（版本无关、WAL 一致），源库以只读打开；
//! - 校验以只读 `SQLITE_OPEN_READ_ONLY` 执行 `PRAGMA integrity_check`，绝不调用
//!   `Store::open`、绝不执行 schema 迁移或时间戳规范化；
//! - 同时核对并备份数据库引用的图片文件，不导出系统凭据、不备份临时截图。

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{backup::Backup, Connection, OpenFlags};

use crate::error::AppError;
use crate::util::safe_filename;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupReport {
    pub backup_db_path: PathBuf,
    pub backup_image_dir: PathBuf,
    pub copied_images: usize,
}

/// 对源 SQLite 库执行一致性热备份，并以只读方式验证目标备份的 `PRAGMA integrity_check`。
/// 不会对源库或备份库运行任何迁移、DDL 或写入。
pub fn backup_database_consistent(src_db: &Path, dst_db: &Path) -> Result<(), AppError> {
    if !src_db.exists() {
        return Err(AppError::path_resolution(format!(
            "源数据库不存在：{}",
            src_db.display()
        )));
    }
    let parent = dst_db
        .parent()
        .ok_or_else(|| AppError::path_resolution("备份目标路径缺少父目录"))?;
    fs::create_dir_all(parent).map_err(|e| AppError::store(format!("创建备份目录失败：{e}")))?;

    let src_conn = Connection::open_with_flags(
        src_db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| AppError::store(format!("只读打开源库失败：{e}")))?;

    let mut dst_conn =
        Connection::open(dst_db).map_err(|e| AppError::store(format!("创建备份库失败：{e}")))?;

    {
        let backup = Backup::new(&src_conn, &mut dst_conn)
            .map_err(|e| AppError::store(format!("初始化 SQLite 备份失败：{e}")))?;
        backup
            .run_to_completion(100, Duration::from_millis(5), None)
            .map_err(|e| AppError::store(format!("执行 SQLite 备份失败：{e}")))?;
    }
    drop(dst_conn);
    drop(src_conn);

    verify_database_integrity_readonly(dst_db)
}

/// 纯只读 `PRAGMA integrity_check`（绝不触发迁移或建表）。
pub fn verify_database_integrity_readonly(db_path: &Path) -> Result<(), AppError> {
    if !db_path.exists() {
        return Err(AppError::path_resolution(format!(
            "待校验数据库不存在：{}",
            db_path.display()
        )));
    }
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| AppError::store(format!("只读打开校验库失败：{e}")))?;

    let result: String = conn
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .map_err(|e| AppError::store(format!("执行 integrity_check 失败：{e}")))?;

    if result != "ok" {
        return Err(AppError::store(format!("数据库完整性校验失败：{result}")));
    }
    Ok(())
}

/// 备份源库与所有被引用的图片文件到指定备份目录，并做完整性校验。
pub fn create_verified_handoff_backup(
    src_db: &Path,
    src_image_dir: &Path,
    backup_dir: &Path,
) -> Result<BackupReport, AppError> {
    let backup_db_path = backup_dir.join("ipaste.sqlite3");
    let backup_image_dir = backup_dir.join("clip-images");
    backup_database_consistent(src_db, &backup_db_path)?;

    let referenced_files = collect_referenced_image_filenames(&backup_db_path)?;
    fs::create_dir_all(&backup_image_dir)
        .map_err(|e| AppError::store(format!("创建图片备份目录失败：{e}")))?;

    let mut copied_images = 0usize;
    for filename in referenced_files {
        let src_file = src_image_dir.join(&filename);
        if !src_file.exists() {
            return Err(AppError::store(format!(
                "引用的图片文件缺失，中止备份：{}",
                src_file.display()
            )));
        }
        let dst_file = backup_image_dir.join(&filename);
        fs::copy(&src_file, &dst_file)
            .map_err(|e| AppError::store(format!("备份图片文件失败：{e}")))?;
        copied_images += 1;
    }

    Ok(BackupReport {
        backup_db_path,
        backup_image_dir,
        copied_images,
    })
}

/// 将已验证备份恢复到指定目标目录（不自动覆盖现有故障副本，由调用方先保留诊断副本）。
pub fn restore_verified_backup(
    backup_dir: &Path,
    restore_dir: &Path,
) -> Result<BackupReport, AppError> {
    let src_backup_db = backup_dir.join("ipaste.sqlite3");
    let src_backup_images = backup_dir.join("clip-images");
    verify_database_integrity_readonly(&src_backup_db)?;
    create_verified_handoff_backup(&src_backup_db, &src_backup_images, restore_dir)
}

fn collect_referenced_image_filenames(db_path: &Path) -> Result<BTreeSet<String>, AppError> {
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| AppError::store(format!("只读打开库查询图片引用失败：{e}")))?;

    let mut files = BTreeSet::new();
    for table in ["clips", "category_items"] {
        let table_exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                [table],
                |row| row.get(0),
            )
            .map_err(|e| AppError::store(e.to_string()))?;
        if !table_exists {
            continue;
        }
        let sql = format!("SELECT content_hash FROM {table} WHERE clip_type = 'image'");
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| AppError::store(e.to_string()))?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| AppError::store(e.to_string()))?;
        for row in rows {
            let hash = row.map_err(|e| AppError::store(e.to_string()))?;
            files.insert(format!("{}.png", safe_filename(&hash)));
        }
    }
    Ok(files)
}
