//! Run with cargo run --release -p ipaste-core --example history_bench.
//! Uses the real Store on an isolated synthetic database, without desktop services.
use std::{sync::Arc, time::Instant};

use ipaste_core::{
    credentials::InMemoryCredentialStore,
    model::SearchResult,
    store::{Store, StorePaths},
};

fn measure(rows: usize, name: &str, run: impl Fn()) {
    for _ in 0..10 {
        run();
    }
    let mut samples = Vec::with_capacity(100);
    for _ in 0..100 {
        let start = Instant::now();
        run();
        samples.push(start.elapsed().as_secs_f64() * 1000.);
    }
    samples.sort_by(f64::total_cmp);
    println!(
        "{rows:5} {name:16} p50={:.3}ms p95={:.3}ms",
        samples[49], samples[94]
    );
}

fn main() {
    for rows in [5_000, 50_000] {
        let dir = tempfile::tempdir().unwrap();
        let paths = StorePaths::new(dir.path().join("history.sqlite"), dir.path().join("images"));
        let store = Store::open(paths, Arc::new(InMemoryCredentialStore::new())).unwrap();
        // 固定比例的混合类型。每 100 条有 1 条同时匹配英文和中文，时间戳按递增顺序生成。
        let conn = store.connect().unwrap();
        conn.execute(
            "WITH RECURSIVE seq(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM seq WHERE n < ?1)
             INSERT INTO clips(id,clip_type,content_hash,preview_text,text,last_captured_at)
             SELECT printf('item-%08d',n),
                    CASE n%10 WHEN 2 THEN 'image' WHEN 3 THEN 'link' ELSE 'text' END,
                    printf('%064x',n), 'preview ' || n,
                    CASE WHEN n%100=1 THEN 'needle 检索 ' ELSE 'sample ' END || n,
                    strftime('%Y-%m-%dT%H:%M:%SZ','now',printf('%d seconds',n-?1))
             FROM seq",
            [rows],
        )
        .unwrap();
        let category = store
            .create_category("saved".into(), "#008080".into())
            .unwrap();
        let item = store
            .save_clip_to_category("item-00000001", &category.id)
            .unwrap();
        store
            .update_clip_content(
                &item.id,
                ipaste_core::model::CollectionKind::Category,
                "saved-only".into(),
            )
            .unwrap();
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
            .unwrap();
        drop(conn);
        measure(rows, "snapshot", || {
            let page = store.snapshot().unwrap().page;
            assert_eq!((page.total_count, page.clips.len()), (rows, 20));
        });
        // Startup only needs the settings. Compare with the former full snapshot
        // on the same database and guard against differences in returned values.
        let expected = store.snapshot().unwrap().settings;
        measure(rows, "startup-settings", || {
            assert_eq!(store.settings().unwrap(), expected);
        });
        measure(rows, "page", || {
            let page = store.list_clips_page(0, 20, "", "all").unwrap();
            assert_eq!(
                (page.text_count, page.image_count),
                (rows - rows / 10, rows / 10)
            );
        });
        measure(rows, "type", || {
            let SearchResult::History { page } =
                store.search_with_fallback(0, 80, "text", "all").unwrap()
            else {
                panic!("missing type match")
            };
            assert_eq!(page.total_count, rows * 8 / 10);
        });
        for (name, query) in [
            ("fts", "needle"),
            ("short", "检索"),
            ("fallback", "saved-only"),
        ] {
            measure(rows, name, || {
                match store.search_with_fallback(0, 80, query, "all").unwrap() {
                    SearchResult::History { page } => {
                        assert_ne!(name, "fallback");
                        assert_eq!(
                            (page.total_count, page.clips.len()),
                            (rows / 100, (rows / 100).min(80))
                        );
                    }
                    SearchResult::CategoryHits { groups } => {
                        assert_eq!(name, "fallback");
                        assert_eq!(groups[0].items[0].id, item.id);
                    }
                }
            });
        }

        measure(rows, "short-tail", || {
            let total = rows / 100;
            let page = store
                .list_clips_page(total - 20, 20, "检索", "all")
                .unwrap();
            assert_eq!((page.total_count, page.clips.len()), (total, 20));
            assert_eq!(page.clips.last().unwrap().id, "item-00000001");
            assert!(!page.has_more);
        });
        measure(rows, "deep-page", || {
            let page = store.list_clips_page(rows - 80, 80, "", "all").unwrap();
            assert_eq!(page.clips.len(), 80);
            assert_eq!(page.clips.last().unwrap().id, "item-00000001");
            assert!(!page.has_more);
        });

        // Keep the original six measurements comparable. Pin one row per hundred afterwards.
        let conn = store.connect().unwrap();
        conn.execute("UPDATE clips SET is_pinned = 1 WHERE rowid % 100 = 0", [])
            .unwrap();
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
            .unwrap();
        drop(conn);
        measure(rows, "pinned-page", || {
            let page = store.list_clips_page(0, 20, "", "all").unwrap();
            assert_eq!(page.clips.len(), 20);
            assert!(page.clips.iter().all(|clip| clip.is_pinned));
        });
        measure(rows, "pin-boundary", || {
            let page = store
                .list_clips_page(rows / 100 - 10, 20, "", "all")
                .unwrap();
            assert_eq!(page.clips.len(), 20);
            assert!(page.clips[..10].iter().all(|clip| clip.is_pinned));
            assert!(page.clips[10..].iter().all(|clip| !clip.is_pinned));
        });
    }
}
