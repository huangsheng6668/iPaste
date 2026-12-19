//! Phase 4 Task 1 & 2：LAN v6 协议、票据单次/TTL、PIN 速率限制、损坏身份 fail-closed、撤销静默拒绝、回环抑制与三态模式门控测试。

use std::sync::Arc;
use std::time::{Duration, Instant};

use ipaste_core::credentials::{CredentialSlot, CredentialStore, InMemoryCredentialStore};
use ipaste_core::model::AutoSyncMode;
use ipaste_sync::lan::identity::{DeviceIdentity, IdentityError};
use ipaste_sync::lan::pair_guard::PairGuard;
use ipaste_sync::lan::protocol::{
    PairRejectReason, SyncClipKind, SyncClipPayload, SyncFrame, PROTOCOL_VERSION, SYNC_ALPN,
};
use ipaste_sync::lan::service::LanSyncService;
use ipaste_sync::lan::ticket::ActiveTicket;

#[test]
fn protocol_version_is_v6_and_alpn_matches() {
    assert_eq!(PROTOCOL_VERSION, 6);
    assert_eq!(SYNC_ALPN, b"ipaste/sync/6");
}

#[test]
fn ticket_is_single_use_and_expires() {
    let mut active = ActiveTicket::issue("node-a".to_string(), "Mac".to_string(), 60);
    let now = Instant::now();
    let token = active.ticket.token.clone();
    // 首次消费成功
    assert!(active
        .verify_and_consume(PROTOCOL_VERSION, &token, now)
        .is_ok());
    // 重放立即拒绝
    assert_eq!(
        active.verify_and_consume(PROTOCOL_VERSION, &token, now),
        Err(PairRejectReason::TicketExpired)
    );

    // 过期后拒绝
    let mut active2 = ActiveTicket::issue("node-a".to_string(), "Mac".to_string(), 5);
    let token2 = active2.ticket.token.clone();
    assert_eq!(
        active2.verify_and_consume(PROTOCOL_VERSION, &token2, now + Duration::from_secs(10)),
        Err(PairRejectReason::TicketExpired)
    );
}

#[test]
fn pin_rate_limit_blocks_brute_force() {
    let mut guard = PairGuard::new();
    let now = Instant::now();
    for _ in 0..5 {
        assert!(guard.check_and_record("peer-brute", now));
    }
    assert!(!guard.check_and_record("peer-brute", now));
    // 窗口过期后恢复
    assert!(guard.check_and_record("peer-brute", now + Duration::from_secs(61)));
}

#[test]
fn corrupt_identity_fails_closed_without_regenerating() {
    let raw_store = Arc::new(InMemoryCredentialStore::new());
    raw_store.insert_raw_for_test(&CredentialSlot::DeviceIdentitySecret, "!!!not-valid-hex!!!");
    let store: Arc<dyn CredentialStore> = raw_store.clone();
    let err = DeviceIdentity::load_or_create(&store).unwrap_err();
    assert_eq!(err, IdentityError::CorruptIdentity);
    // 绝不静默覆盖已有损坏条目
    assert!(raw_store.read_device_identity().is_err());
}

#[test]
fn loopback_pairing_ticket_and_text_sync() {
    let store: Arc<dyn CredentialStore> = Arc::new(InMemoryCredentialStore::new());
    let mut host = LanSyncService::new("HostPC".to_string(), &store).unwrap();
    host.start();
    let ticket = host.create_pairing_ticket(120).unwrap();
    let now = Instant::now();
    let resp = host.handle_pair_request("peer-1", PROTOCOL_VERSION, &ticket.token, "GuestMac", now);
    assert!(matches!(
        resp,
        SyncFrame::PairResponse { accepted: true, .. }
    ));
    assert_eq!(host.pending_approvals().len(), 1);

    let device = host.approve_pairing("peer-1").unwrap();
    assert_eq!(device.device_name, "GuestMac");
    let targets = host.plan_auto_push(SyncClipKind::Text, "hash-1");
    assert_eq!(targets, vec!["peer-1".to_string()]);

    host.shutdown();
    assert!(!host.is_running());
    assert!(host.pending_approvals().is_empty());
}

#[test]
fn pin_discovery_broadcast_and_ttl_expiry() {
    let store_a: Arc<dyn CredentialStore> = Arc::new(InMemoryCredentialStore::new());
    let store_b: Arc<dyn CredentialStore> = Arc::new(InMemoryCredentialStore::new());
    let mut host = LanSyncService::new("Host".to_string(), &store_a).unwrap();
    let mut guest = LanSyncService::new("Guest".to_string(), &store_b).unwrap();
    host.start();
    guest.start();

    let snap = host.start_pin_pairing("123456", 120).unwrap();
    let t0 = Instant::now();
    guest.record_nearby_broadcast(snap, t0);
    assert_eq!(
        guest.list_nearby_peers(t0 + Duration::from_secs(3)).len(),
        1
    );
    // 超过 8s TTL 自动过期
    assert!(guest
        .list_nearby_peers(t0 + Duration::from_secs(9))
        .is_empty());
}

#[test]
fn revoked_device_is_silently_rejected() {
    let store: Arc<dyn CredentialStore> = Arc::new(InMemoryCredentialStore::new());
    let mut host = LanSyncService::new("Host".to_string(), &store).unwrap();
    host.start();
    let t1 = host.create_pairing_ticket(120).unwrap();
    let now = Instant::now();
    let _ = host.handle_pair_request("peer-rev", PROTOCOL_VERSION, &t1.token, "OldPhone", now);
    host.approve_pairing("peer-rev").unwrap();
    host.revoke_device("peer-rev").unwrap();

    // 撤销后即使拿到新票据也必须静默拒绝且不弹出审批
    let t2 = host.create_pairing_ticket(120).unwrap();
    let resp = host.handle_pair_request("peer-rev", PROTOCOL_VERSION, &t2.token, "OldPhone", now);
    assert!(matches!(
        resp,
        SyncFrame::PairResponse {
            accepted: false,
            reason: Some(PairRejectReason::Revoked),
            ..
        }
    ));
    assert!(host.pending_approvals().is_empty());
}

#[test]
fn loopback_clip_does_not_echo_back() {
    let store: Arc<dyn CredentialStore> = Arc::new(InMemoryCredentialStore::new());
    let mut host = LanSyncService::new("Host".to_string(), &store).unwrap();
    host.start();
    let t = host.create_pairing_ticket(120).unwrap();
    let _ = host.handle_pair_request("peer-1", PROTOCOL_VERSION, &t.token, "Peer", Instant::now());
    host.approve_pairing("peer-1").unwrap();

    let payload = SyncClipPayload {
        transfer_id: "tx-1".to_string(),
        kind: SyncClipKind::Text,
        content_hash: "hash-loopback".to_string(),
        text: "from remote".to_string(),
        image_base64: None,
        display_name: None,
        created_at: "2026-12-20T00:00:00Z".to_string(),
    };
    let ack = host.handle_remote_clip_push("peer-1", &payload);
    assert!(matches!(
        ack,
        SyncFrame::ClipTransferAck { accepted: true, .. }
    ));
    // 刚写入本地的远端哈希被回环抑制，不再回推
    assert!(host
        .plan_auto_push(SyncClipKind::Text, "hash-loopback")
        .is_empty());
}

#[test]
fn append_copy_merge_does_not_auto_push() {
    let store: Arc<dyn CredentialStore> = Arc::new(InMemoryCredentialStore::new());
    let mut host = LanSyncService::new("Host".to_string(), &store).unwrap();
    host.start();
    let t = host.create_pairing_ticket(120).unwrap();
    let _ = host.handle_pair_request("peer-1", PROTOCOL_VERSION, &t.token, "Peer", Instant::now());
    host.approve_pairing("peer-1").unwrap();

    host.set_append_copy_merging(true);
    assert!(host
        .plan_auto_push(SyncClipKind::Text, "hash-merge")
        .is_empty());
    host.set_append_copy_merging(false);
    assert_eq!(
        host.plan_auto_push(SyncClipKind::Text, "hash-merge").len(),
        1
    );
}

#[test]
fn send_and_receive_auto_sync_modes_are_enforced() {
    let store: Arc<dyn CredentialStore> = Arc::new(InMemoryCredentialStore::new());
    let mut host = LanSyncService::new("Host".to_string(), &store).unwrap();
    host.start();
    let t = host.create_pairing_ticket(120).unwrap();
    let _ = host.handle_pair_request("peer-1", PROTOCOL_VERSION, &t.token, "Peer", Instant::now());
    host.approve_pairing("peer-1").unwrap();

    // 默认 TextOnly：拒绝图片自动推/收
    assert!(host.plan_auto_push(SyncClipKind::Image, "img-1").is_empty());
    let img_payload = SyncClipPayload {
        transfer_id: "tx-img".to_string(),
        kind: SyncClipKind::Image,
        content_hash: "img-1".to_string(),
        text: String::new(),
        image_base64: Some("AAAA".to_string()),
        display_name: None,
        created_at: "2026-12-20T00:00:00Z".to_string(),
    };
    assert!(matches!(
        host.handle_remote_clip_push("peer-1", &img_payload),
        SyncFrame::ClipTransferAck {
            accepted: false,
            ..
        }
    ));

    // 切到 All 后放行图片，切到 Off 后全部拦截
    host.set_device_modes("peer-1", AutoSyncMode::All, AutoSyncMode::All)
        .unwrap();
    assert_eq!(host.plan_auto_push(SyncClipKind::Image, "img-2").len(), 1);
    assert!(matches!(
        host.handle_remote_clip_push("peer-1", &img_payload),
        SyncFrame::ClipTransferAck { accepted: true, .. }
    ));

    host.set_device_modes("peer-1", AutoSyncMode::Off, AutoSyncMode::Off)
        .unwrap();
    assert!(host.plan_auto_push(SyncClipKind::Text, "txt-1").is_empty());
}
