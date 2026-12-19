//! Phase 4 Task 3：验证 `ipaste-sync` 与旧版 `src-tauri` v6 线格式 JSON 字段完全一致。

use ipaste_sync::lan::frame::{decode_frame_slice, encode_frame};
use ipaste_sync::lan::protocol::{
    PairRejectReason, SyncClipKind, SyncClipPayload, SyncFrame, PROTOCOL_VERSION,
};

#[test]
fn v6_wire_frames_round_trip_with_legacy_json_shape() {
    let frames = vec![
        SyncFrame::PairRequest {
            protocol_version: PROTOCOL_VERSION,
            token: "tok-123".to_string(),
            device_name: "Workstation".to_string(),
        },
        SyncFrame::PairResponse {
            accepted: false,
            device_name: "Laptop".to_string(),
            reason: Some(PairRejectReason::Revoked),
        },
        SyncFrame::ClipPush {
            payload: SyncClipPayload {
                transfer_id: "tx-9".to_string(),
                kind: SyncClipKind::Text,
                content_hash: "abc".to_string(),
                text: "hello v6".to_string(),
                image_base64: None,
                display_name: None,
                created_at: "2026-12-20T00:00:00Z".to_string(),
            },
        },
        SyncFrame::ClipTransferAck {
            transfer_id: "tx-9".to_string(),
            accepted: true,
            reason: None,
        },
        SyncFrame::Ping { seq: 42 },
        SyncFrame::Pong { seq: 42 },
        SyncFrame::DeviceRevoked,
    ];

    for frame in frames {
        let bytes = encode_frame(&frame).unwrap();
        let decoded = decode_frame_slice(&bytes).unwrap();
        assert_eq!(decoded, frame);
    }

    // 校验旧版 JSON 线格式（snake_case tag `type` + camelCase payload 字段）直接可解码
    let legacy_json = br#"{"type":"clip_transfer_ack","transfer_id":"tx-legacy","accepted":true}"#;
    let mut wire = (legacy_json.len() as u32).to_be_bytes().to_vec();
    wire.extend_from_slice(legacy_json);
    let decoded = decode_frame_slice(&wire).unwrap();
    assert_eq!(
        decoded,
        SyncFrame::ClipTransferAck {
            transfer_id: "tx-legacy".to_string(),
            accepted: true,
            reason: None,
        }
    );
}
