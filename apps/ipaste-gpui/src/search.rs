//! 面板搜索与类型计数语义（对齐 `ipaste-core` SQL 查询）。

use ipaste_core::model::{Category, CategoryItem, ClipItem};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TypeFilter {
    #[default]
    All,
    Text,
    Image,
}

impl TypeFilter {
    pub fn as_db_str(self) -> &'static str {
        match self {
            TypeFilter::All => "all",
            TypeFilter::Text => "text",
            TypeFilter::Image => "image",
        }
    }

    pub fn cycle(self, delta: i32) -> Self {
        const ORDER: [TypeFilter; 3] = [TypeFilter::All, TypeFilter::Text, TypeFilter::Image];
        let idx = ORDER.iter().position(|t| *t == self).unwrap_or(0) as i32;
        let next = (idx + delta).rem_euclid(ORDER.len() as i32) as usize;
        ORDER[next]
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchItem<'a> {
    pub clip_type: &'a str,
    pub display_name: Option<&'a str>,
    pub preview_text: &'a str,
    pub text: &'a str,
}

impl<'a> From<&'a ClipItem> for SearchItem<'a> {
    fn from(item: &'a ClipItem) -> Self {
        Self {
            clip_type: &item.clip_type,
            display_name: item.display_name.as_deref(),
            preview_text: &item.preview_text,
            text: &item.text,
        }
    }
}

impl<'a> From<&'a CategoryItem> for SearchItem<'a> {
    fn from(item: &'a CategoryItem) -> Self {
        Self {
            clip_type: &item.clip_type,
            display_name: item.display_name.as_deref(),
            preview_text: &item.preview_text,
            text: &item.text,
        }
    }
}

pub fn normalize_query(raw: &str) -> String {
    raw.trim().to_lowercase()
}

pub fn matches_type(clip_type: &str, filter: TypeFilter) -> bool {
    match filter {
        TypeFilter::All => true,
        TypeFilter::Image => clip_type == "image",
        TypeFilter::Text => clip_type != "image",
    }
}

/// 与 `store/clips.rs` 完全一致的子串匹配：
/// - 图片行不匹配文件路径 `text`，改用 `"图片 image"` 标签与 `display_name`/`preview_text`；
/// - 文本/链接/颜色行匹配 `display_name`、`preview_text`、`clip_type` 与 `text`。
pub fn matches_item(item: &SearchItem<'_>, raw_query: &str) -> bool {
    matches_normalized(item, &normalize_query(raw_query))
}

pub(crate) fn matches_normalized(item: &SearchItem<'_>, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    if item
        .display_name
        .is_some_and(|name| name.to_lowercase().contains(query))
    {
        return true;
    }
    if item.preview_text.to_lowercase().contains(query) {
        return true;
    }
    if item.clip_type.to_lowercase().contains(query) {
        return true;
    }
    if item.clip_type == "image" {
        "图片 image".contains(query)
    } else {
        item.text.to_lowercase().contains(query)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypeCounts {
    pub total: usize,
    pub text: usize,
    pub image: usize,
}

pub fn count_by_type<'a>(
    items: impl IntoIterator<Item = SearchItem<'a>>,
    raw_query: &str,
    filter: TypeFilter,
) -> TypeCounts {
    let query = normalize_query(raw_query);
    let mut total = 0usize;
    let mut text = 0usize;
    let mut image = 0usize;
    for item in items {
        if !matches_normalized(&item, &query) {
            continue;
        }
        if item.clip_type == "image" {
            image += 1;
        } else {
            text += 1;
        }
        if matches_type(item.clip_type, filter) {
            total += 1;
        }
    }
    TypeCounts { total, text, image }
}

/// 历史优先、历史无命中才按分类顺序回退的纯对照函数。
pub fn filter_history_or_fallback<'a>(
    history: &'a [ClipItem],
    categories: &'a [Category],
    category_items: &'a [CategoryItem],
    raw_query: &str,
    filter: TypeFilter,
) -> (
    Vec<&'a ClipItem>,
    Vec<(&'a Category, Vec<&'a CategoryItem>)>,
) {
    let query = normalize_query(raw_query);
    let hist_hits: Vec<&ClipItem> = history
        .iter()
        .filter(|c| matches_type(&c.clip_type, filter) && matches_normalized(&(*c).into(), &query))
        .collect();
    if !hist_hits.is_empty() {
        return (hist_hits, Vec::new());
    }

    let mut groups = Vec::new();
    for cat in categories {
        let hits: Vec<&CategoryItem> = category_items
            .iter()
            .filter(|i| {
                i.category_id == cat.id
                    && matches_type(&i.clip_type, filter)
                    && matches_normalized(&(*i).into(), &query)
            })
            .collect();
        if !hits.is_empty() {
            groups.push((cat, hits));
        }
    }
    (Vec::new(), groups)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_clip(id: &str, clip_type: &str, name: Option<&str>, text: &str) -> ClipItem {
        ClipItem {
            id: id.into(),
            clip_type: clip_type.into(),
            content_hash: format!("h-{id}"),
            display_name: name.map(str::to_string),
            preview_text: if clip_type == "image" {
                "Image 64x64".into()
            } else {
                text.into()
            },
            text: text.into(),
            source_app: None,
            last_captured_at: "2026-12-20T00:00:00Z".into(),
            favorite_count: 0,
            is_pinned: false,
        }
    }

    #[test]
    fn search_matrix_matches_rust_and_ts_semantics() {
        let text_item = mk_clip("1", "text", Some("Auth Note"), "Bearer token body");
        let link_item = mk_clip("2", "link", None, "https://example.invalid/docs");
        let img_item = mk_clip("3", "image", None, "C:\\secret_path\\foo.png");

        assert!(matches_item(&(&text_item).into(), ""));
        assert!(matches_item(&(&text_item).into(), "  AUTH "));
        assert!(matches_item(&(&link_item).into(), "link"));
        // 图片不匹配本地路径字符串，但匹配 "图片" / "image"
        assert!(!matches_item(&(&img_item).into(), "secret_path"));
        assert!(matches_item(&(&img_item).into(), "图片"));
        assert!(matches_item(&(&img_item).into(), "IMAGE"));

        let counts = count_by_type(
            [(&text_item).into(), (&link_item).into(), (&img_item).into()],
            "",
            TypeFilter::Text,
        );
        assert_eq!(
            counts,
            TypeCounts {
                total: 2,
                text: 2,
                image: 1
            }
        );

        assert_eq!(TypeFilter::All.cycle(1), TypeFilter::Text);
        assert_eq!(TypeFilter::Text.cycle(1), TypeFilter::Image);
        assert_eq!(TypeFilter::Image.cycle(1), TypeFilter::All);
        assert_eq!(TypeFilter::All.cycle(-1), TypeFilter::Image);
    }

    #[test]
    fn history_first_then_category_fallback_order() {
        let hist = vec![mk_clip("h1", "text", None, "hello history")];
        let cats = vec![Category {
            id: "c1".into(),
            name: "Saved".into(),
            color: "#0f766e".into(),
            sort_order: 0,
            created_at: "2026-12-20T00:00:00Z".into(),
            updated_at: "2026-12-20T00:00:00Z".into(),
        }];
        let cat_items = vec![CategoryItem {
            id: "ci1".into(),
            category_id: "c1".into(),
            clip_snapshot_id: "s1".into(),
            clip_type: "text".into(),
            content_hash: "hc1".into(),
            display_name: None,
            preview_text: "saved only snippet".into(),
            text: "saved only snippet".into(),
            sort_order: 0,
            created_at: "2026-12-20T00:00:00Z".into(),
            updated_at: "2026-12-20T00:00:00Z".into(),
            sync_state: "local".into(),
            is_pinned: false,
        }];

        let (h, g) = filter_history_or_fallback(&hist, &cats, &cat_items, "hello", TypeFilter::All);
        assert_eq!(h.len(), 1);
        assert!(g.is_empty());

        let (h2, g2) =
            filter_history_or_fallback(&hist, &cats, &cat_items, "saved only", TypeFilter::All);
        assert!(h2.is_empty());
        assert_eq!(g2.len(), 1);
        assert_eq!(g2[0].1[0].id, "ci1");
    }
}
