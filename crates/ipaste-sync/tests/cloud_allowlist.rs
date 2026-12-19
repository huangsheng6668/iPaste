//! Phase 4 Task 4：云同步白名单（仅已保存文本类分类与 tombstones，排除历史/图片/文件）、凭据隔离与 401/Keep/Replace/Clear 测试。

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use ipaste_core::credentials::{CredentialStore, InMemoryCredentialStore};
use ipaste_core::model::{Category, CategoryItem, Tombstone};
use ipaste_sync::cloud::client::CloudSyncError;
use ipaste_sync::cloud::service::{CloudSyncService, KeyUpdate};

fn spawn_cloud_mock(status: u16) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let captured = Arc::new(Mutex::new(Vec::new()));
    let captured_c = Arc::clone(&captured);
    thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let mut content_length = 0usize;
            let mut header_end = None;
            while let Ok(n) = stream.read(&mut tmp) {
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
                if header_end.is_none() {
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        header_end = Some(pos + 4);
                        let headers = String::from_utf8_lossy(&buf[..pos]);
                        for line in headers.lines() {
                            if let Some((k, v)) = line.split_once(':') {
                                if k.eq_ignore_ascii_case("content-length") {
                                    content_length = v.trim().parse().unwrap_or(0);
                                }
                            }
                        }
                    }
                }
                if let Some(end) = header_end {
                    if buf.len() >= end + content_length {
                        break;
                    }
                }
            }
            captured_c
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(&buf).to_string());
            let resp = format!(
                "HTTP/1.1 {status} Mock\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    (format!("http://{addr}"), captured)
}

fn item(id: &str, clip_type: &str, text: &str) -> CategoryItem {
    CategoryItem {
        id: id.to_string(),
        category_id: "cat-1".to_string(),
        clip_snapshot_id: format!("snap-{id}"),
        clip_type: clip_type.to_string(),
        content_hash: format!("hash-{id}"),
        display_name: None,
        preview_text: text.to_string(),
        text: text.to_string(),
        sort_order: 0,
        created_at: "2026-12-20T00:00:00Z".to_string(),
        updated_at: "2026-12-20T00:00:00Z".to_string(),
        sync_state: "pending".to_string(),
        is_pinned: false,
    }
}

#[test]
fn cloud_sync_excludes_history_images_and_files_and_sends_allowlisted_payload() {
    let canary_key = "CANARY-CLOUD-KEY-7777";
    let (url, captured) = spawn_cloud_mock(200);
    let creds: Arc<dyn CredentialStore> = Arc::new(InMemoryCredentialStore::new());
    let mut service =
        CloudSyncService::new(creds, Duration::from_secs(2), Duration::from_secs(2)).unwrap();
    let view = service
        .save_settings(url, KeyUpdate::Replace(canary_key.to_string()), true)
        .unwrap();
    assert!(view.has_api_key);

    let categories = vec![Category {
        id: "cat-1".to_string(),
        name: "Snippets".to_string(),
        color: "#0f766e".to_string(),
        sort_order: 0,
        created_at: "2026-12-20T00:00:00Z".to_string(),
        updated_at: "2026-12-20T00:00:00Z".to_string(),
    }];
    let items = vec![
        item("i-text", "text", "saved snippet"),
        item("i-img", "image", "clip-images/secret.png"),
        item("i-file", "file", "C:\\secret.pdf"),
    ];
    let tombstones = vec![Tombstone {
        entity: "category_item".to_string(),
        entity_id: "deleted-1".to_string(),
        created_at: "2026-12-20T00:00:00Z".to_string(),
    }];

    let pushed = service.sync_now(categories, items, tombstones).unwrap();
    assert_eq!(pushed.category_items.len(), 1);
    assert_eq!(pushed.category_items[0].id, "i-text");
    assert_eq!(pushed.tombstones.len(), 1);

    let raw = &captured.lock().unwrap()[0];
    let (_, body) = raw.split_once("\r\n\r\n").unwrap();
    assert!(body.contains("saved snippet"));
    assert!(body.contains("deleted-1"));
    assert!(!body.contains("secret.png"));
    assert!(!body.contains("secret.pdf"));
    // API Key 绝不能出现在请求体中
    assert!(!body.contains(canary_key));
}

#[test]
fn cloud_sync_handles_401_and_key_update_keep_replace_clear() {
    let (url, _) = spawn_cloud_mock(401);
    let creds: Arc<dyn CredentialStore> = Arc::new(InMemoryCredentialStore::new());
    let mut service =
        CloudSyncService::new(creds, Duration::from_secs(2), Duration::from_secs(2)).unwrap();
    service
        .save_settings(url.clone(), KeyUpdate::Replace("k1".to_string()), true)
        .unwrap();
    // KeepExisting 保留已有密钥
    let view = service
        .save_settings(url, KeyUpdate::KeepExisting, true)
        .unwrap();
    assert!(view.has_api_key);

    let err = service
        .sync_now(Vec::new(), Vec::new(), Vec::new())
        .unwrap_err();
    assert_eq!(err, CloudSyncError::AuthFailed(401));

    // Clear 清除密钥
    let cleared = service
        .save_settings("http://127.0.0.1:9".to_string(), KeyUpdate::Clear, false)
        .unwrap();
    assert!(!cleared.has_api_key);
}
