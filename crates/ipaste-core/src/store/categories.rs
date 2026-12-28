//! 分类编辑和快照保存。写入与返回的分类列表使用同一个事务。
use std::collections::HashSet;

use rusqlite::{params, Connection, TransactionBehavior};

use super::Store;
use crate::error::AppError;
use crate::model::Category;
use crate::util::{clean_category_name, now};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipVersion {
    pub id: String,
    pub content_hash: String,
}

#[derive(Debug)]
pub enum CategoryChange {
    Create {
        name: String,
        color: String,
        source: Option<ClipVersion>,
    },
    Save {
        source: ClipVersion,
        category_id: String,
    },
    Edit {
        original: Category,
        name: String,
        color: String,
    },
    Reorder {
        original: Vec<String>,
        order: Vec<String>,
    },
}

pub(super) fn clean_color(color: String) -> String {
    let color = color.trim();
    if color.starts_with('#')
        && matches!(color.len(), 4 | 7)
        && color[1..].bytes().all(|c| c.is_ascii_hexdigit())
    {
        color.to_owned()
    } else {
        "#0D9488".to_string()
    }
}

impl Store {
    pub(super) fn category_transaction<T>(
        &self,
        write: impl FnOnce(&Connection) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let mut conn = self.connect()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| AppError::store(e.to_string()))?;
        let result = write(&tx)?;
        tx.commit().map_err(|e| AppError::store(e.to_string()))?;
        Ok(result)
    }

    pub fn change_category(&self, change: CategoryChange) -> Result<Vec<Category>, AppError> {
        self.category_transaction(|conn| {
            match change {
                CategoryChange::Create {
                    name,
                    color,
                    source,
                } => {
                    let category = self.insert_category(conn, name, color)?;
                    if let Some(source) = source {
                        self.insert_snapshot(
                            conn,
                            &source.id,
                            Some(&source.content_hash),
                            &category.id,
                        )?;
                    }
                }
                CategoryChange::Save {
                    source,
                    category_id,
                } => {
                    self.insert_snapshot(
                        conn,
                        &source.id,
                        Some(&source.content_hash),
                        &category_id,
                    )?;
                }
                CategoryChange::Edit {
                    original,
                    name,
                    color,
                } => {
                    let name = clean_category_name(name).map_err(AppError::invalid_input)?;
                    let affected = conn
                        .execute(
                            "UPDATE categories SET name = ?1, color = ?2, updated_at = ?3
                         WHERE id = ?4 AND name = ?5 AND color = ?6",
                            params![
                                name,
                                clean_color(color),
                                now(),
                                original.id,
                                original.name,
                                original.color
                            ],
                        )
                        .map_err(|e| AppError::store(e.to_string()))?;
                    if affected == 0 {
                        return Err(AppError::invalid_input("分类已修改或移除，请重新打开分类"));
                    }
                }
                CategoryChange::Reorder { original, order } => {
                    let current = self.list_categories_with_conn(conn)?;
                    let ids: HashSet<_> = order.iter().collect();
                    if order.len() != current.len()
                        || ids.len() != current.len()
                        || !current.iter().map(|c| &c.id).eq(original.iter())
                        || !original.iter().all(|id| ids.contains(id))
                    {
                        return Err(AppError::invalid_input("分类列表已变化，请重新排序"));
                    }
                    let ts = now();
                    let mut update = conn
                        .prepare(
                            "UPDATE categories SET sort_order = ?1, updated_at = ?2
                         WHERE id = ?3 AND sort_order != ?1",
                        )
                        .map_err(|e| AppError::store(e.to_string()))?;
                    for (index, id) in order.iter().enumerate() {
                        update
                            .execute(params![index as i64, ts, id])
                            .map_err(|e| AppError::store(e.to_string()))?;
                    }
                }
            }
            self.list_categories_with_conn(conn)
        })
    }
}
