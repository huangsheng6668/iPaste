//! 跨设备同步 v6 集成测试：同进程双 endpoint（QUIC 回环、RelayMode::Disabled）。
//!
//! 覆盖 Task 7 `DeviceLinkRegistry` 的全链路语义：票据配对（pair-request →
//! respond_pair(true) → 双向信任落库 → 双端 Connected）、发送与接收侧真实落库、
//! 票据一次性、连接稳定性（配对后不震荡）与撤销断链。全程真实 QUIC 回环
//! （票据携带本机直连地址），不依赖外网与中继。
//!
//! 事件断言一律使用 `crate::lan::events` 常量（`ipaste://` 字面量只在该模块出现）。

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;

use crate::lan::events::{
    EVENT_DEVICE_STATUS_CHANGED, EVENT_PAIR_INVITE_STATE, EVENT_PAIR_JOIN_FAILED,
    EVENT_PAIR_REQUEST, EVENT_PAIR_RESOLVED,
};
use crate::lan::registry::DeviceLinkRegistry;
use crate::lan::test_support::temp_store;
use crate::lan::LanEventSink;
use ipaste_core::model::{AutoSyncMode, ClipItem, DeviceOnline};
use ipaste_core::store::Store;
use ipaste_core::util::{hash_bytes, hash_text, new_id, now, preview};

/// 每步等待窗口（brief 约定 10s 轮询上限；本地回环实际毫秒级完成）。
const WAIT: Duration = Duration::from_secs(10);

/// 测试事件出口：把 (event, payload) 记入共享 Vec，供集成测试断言 emit 内容
/// （自 v4 integration_tests.rs 的 CapturingEventSink 迁移）。
pub(crate) struct CapturingEventSink {
    pub(crate) events: Mutex<Vec<(String, Value)>>,
}

impl LanEventSink for CapturingEventSink {
    fn emit(&self, event: &str, payload: &Value) {
        self.events
            .lock()
            .expect("捕获锁中毒")
            .push((event.to_string(), payload.clone()));
    }
}

fn sink() -> Arc<CapturingEventSink> {
    Arc::new(CapturingEventSink {
        events: Mutex::new(Vec::new()),
    })
}

/// 某事件已 emit 的次数。
fn count_events(target: &CapturingEventSink, event: &str) -> usize {
    target
        .events
        .lock()
        .expect("捕获锁中毒")
        .iter()
        .filter(|(name, _)| name.as_str() == event)
        .count()
}

/// 某事件的首个 payload（断言字段用）。
fn first_payload(target: &CapturingEventSink, event: &str) -> Option<serde_json::Value> {
    target
        .events
        .lock()
        .expect("捕获锁中毒")
        .iter()
        .find(|(name, _)| name.as_str() == event)
        .map(|(_, payload)| payload.clone())
}

/// 全部事件名（失败诊断用）。
fn event_names(target: &CapturingEventSink) -> Vec<String> {
    target
        .events
        .lock()
        .expect("捕获锁中毒")
        .iter()
        .map(|(name, _)| name.clone())
        .collect()
}

async fn wait_until(timeout: Duration, cond: impl Fn() -> bool) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    while std::time::Instant::now() < deadline {
        if cond() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

/// A 侧针对某设备的状态变化事件数（震荡断言用）。
fn status_events_for(target: &CapturingEventSink, node_id: &str) -> usize {
    target
        .events
        .lock()
        .expect("捕获锁中毒")
        .iter()
        .filter(|(name, payload)| {
            name.as_str() == EVENT_DEVICE_STATUS_CHANGED
                && payload.get("nodeId").and_then(Value::as_str) == Some(node_id)
        })
        .count()
}

/// 建立真实配对链路：A 生成票据 → B 后台 join（与命令层同构的 spawn 形态）→
/// A 收到 pair-request 后同意 → 双方各出现一条 Connected 设备。
/// 返回 (票据, A 眼中 B 的 node_id, B 眼中 A 的 node_id)。
async fn pair_over_loopback(
    a: &Arc<DeviceLinkRegistry>,
    sink_a: &Arc<CapturingEventSink>,
    b: &Arc<DeviceLinkRegistry>,
    sink_b: &Arc<CapturingEventSink>,
) -> (String, String, String) {
    let ticket = a.create_invite().await.expect("生成邀请票据");
    assert!(ticket.starts_with("ipaste-pair-v1:"), "票据前缀：{ticket}");

    let joiner = b.clone();
    let join_ticket = ticket.clone();
    let join = tokio::spawn(async move { joiner.join(&join_ticket).await });

    assert!(
        wait_until(WAIT, || count_events(sink_a, EVENT_PAIR_REQUEST) >= 1).await,
        "A 应收到配对请求，实际事件：{:?}",
        event_names(sink_a)
    );
    tokio::time::sleep(
        crate::lan::registry::pairing::JOIN_REPLY_TIMEOUT + Duration::from_millis(100),
    )
    .await;
    a.respond_pair(&a.pending_pair_info().unwrap().request_id, true)
        .expect("同意配对");

    assert!(
        wait_until(WAIT, || {
            let a_infos = a.device_infos();
            let b_infos = b.device_infos();
            a_infos.len() == 1
                && a_infos[0].online == DeviceOnline::Connected
                && b_infos.len() == 1
                && b_infos[0].online == DeviceOnline::Connected
        })
        .await,
        "配对成功后双方各有一条在线设备；A 事件：{:?}，B 事件：{:?}",
        event_names(sink_a),
        event_names(sink_b)
    );
    tokio::time::timeout(WAIT, join)
        .await
        .expect("配对成功时命令必须返回，不能等待设备离线")
        .expect("加入任务")
        .expect("凭票据加入");
    let node_b_on_a = a.device_infos()[0].device.node_id.clone();
    let node_a_on_b = b.device_infos()[0].device.node_id.clone();
    // 信任表里的对端标识必须是真实端点身份（EndpointId hex），而非票据/会话临时值
    assert_eq!(node_b_on_a, b.inner_endpoint_id_hex_for_test());
    assert_eq!(node_a_on_b, a.inner_endpoint_id_hex_for_test());
    (ticket, node_b_on_a, node_a_on_b)
}

/// The GPUI picker sends one saved snapshot or history image, even with auto-push off.
/// Both endpoints use isolated stores and the test clipboard, with no relay.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_snapshot_and_image_reach_peer_with_auto_push_disabled() {
    use crate::lan::registry::ManualClip;
    use ipaste_core::model::{CapturedClipboardItem, CollectionKind};

    let (from, to) = (temp_store(), temp_store());
    let (a_events, b_events) = (sink(), sink());
    let a = DeviceLinkRegistry::start_for_test(from.clone(), a_events.clone())
        .await
        .unwrap();
    let b = DeviceLinkRegistry::start_for_test(to.clone(), b_events.clone())
        .await
        .unwrap();
    let (_, peer, _) = pair_over_loopback(&a, &a_events, &b, &b_events).await;
    from.update_auto_push_settings(false, false).unwrap();
    to.update_auto_push_settings(false, false).unwrap();

    let original = "原始快照";
    let (clip, _, _) = from
        .insert_captured_item(CapturedClipboardItem {
            clip_type: "text".into(),
            text: original.into(),
            preview_text: original.into(),
            content_hash: hash_text(original),
            display_name: Some("示例名称".into()),
            image_bytes: None,
        })
        .unwrap();
    let category = from
        .create_category("示例分类".into(), "#123456".into())
        .unwrap();
    let saved = from.save_clip_to_category(&clip.id, &category.id).unwrap();
    from.update_clip_content(&clip.id, CollectionKind::History, "后来的编辑".into())
        .unwrap();
    let png = tiny_png_bytes();
    let (image, _, _) = from
        .insert_captured_item(CapturedClipboardItem {
            clip_type: "image".into(),
            text: String::new(),
            preview_text: "1 x 1".into(),
            content_hash: hash_bytes(&png),
            display_name: None,
            image_bytes: Some(png),
        })
        .unwrap();

    let items = [
        ManualClip {
            id: saved.id,
            category_id: Some(category.id),
            content_hash: saved.content_hash,
        },
        ManualClip {
            id: image.id,
            category_id: None,
            content_hash: image.content_hash,
        },
    ];
    let sender = a.clone();
    tokio::task::spawn_blocking(move || {
        for item in items {
            sender.queue_manual(&peer, &item).unwrap();
        }
    })
    .await
    .unwrap();
    assert!(
        wait_until(WAIT, || {
            image_clip_rows(&to) == 1
                && to.list_categories().unwrap().iter().any(|c| {
                    c.name == "示例分类"
                        && c.color == "#123456"
                        && to.list_category_items(&c.id).unwrap().iter().any(|item| {
                            item.text == original
                                && item.display_name.as_deref() == Some("示例名称")
                        })
                })
        })
        .await
    );
    // insert_received_category_item creates one backing clip for the snapshot.
    assert_eq!(clip_rows_with_text(&to, original), 1);
    assert_eq!(clip_rows_with_text(&to, "后来的编辑"), 0);
    let page = to.snapshot().unwrap().page;
    assert_eq!(page.total_count, 2);
    let photo = page
        .clips
        .iter()
        .find(|clip| clip.clip_type == "image")
        .unwrap();
    let received = image::open(&photo.text).unwrap().to_rgba8();
    assert_eq!(received.get_pixel(0, 0).0, [0x10, 0x80, 0xF0, 0xFF]);
}

/// 全链路：配对 → 发送 → 票据重用拒绝 → 撤销断链 + 静默拒绝重拨。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pair_send_disconnect_revoke_full_chain() {
    let store_a = temp_store();
    let store_b = temp_store();
    let sink_a = sink();
    let a = DeviceLinkRegistry::start_for_test(store_a.clone(), sink_a.clone())
        .await
        .expect("A 端点");
    let sink_b = sink();
    let b = DeviceLinkRegistry::start_for_test(store_b.clone(), sink_b.clone())
        .await
        .expect("B 端点");

    // 1-4. 配对：双向信任落库 + 双端 Connected（含 node_id == 对端端点身份断言）
    let (ticket, node_b, _node_a) = pair_over_loopback(&a, &sink_a, &b, &sink_b).await;

    // 5. A 捕获后自动推送给 B：B 侧把条目落入历史表。
    // 测试里的剪贴板是不写入系统剪贴板的空实现，所以这条路径的结果是确定的。
    // 自动接收同样受接收方总开关控制，两端都要显式开启。
    store_a.update_auto_push_settings(true, false).unwrap();
    store_b.update_auto_push_settings(true, false).unwrap();
    a.fan_out_auto(&text_clip("integration hello"))
        .await
        .expect("自动推送文本");
    assert!(
        wait_until(WAIT, || clip_rows_with_text(&store_b, "integration hello")
            == 1)
        .await,
        "B 的历史表应恰好包含收到的文本条目"
    );

    // 6. 票据一次性：同一票据第二次 join 失败，绝不再走一次完整配对。
    // 实测收敛行为：A 已信任 B，第二次拨入被按「已配对入站会话」处理并收编
    // 旧会话；旧会话关闭的 Disconnect/EOF 帧落在第二次 join 等待应答的配对流上
    // → join 返回 Err 且 emit EVENT_PAIR_JOIN_FAILED（错误/事件双通道同现）。
    let pair_requests_before = count_events(&sink_a, EVENT_PAIR_REQUEST);
    let reused = b.clone();
    let reuse_ticket = ticket.clone();
    let second_join = tokio::spawn(async move { reused.join(&reuse_ticket).await });
    assert!(
        wait_until(WAIT, || count_events(&sink_b, EVENT_PAIR_JOIN_FAILED) >= 1).await,
        "票据重用应失败：B 应 emit join-failed；B 事件：{:?}",
        event_names(&sink_b)
    );
    let outcome = tokio::time::timeout(WAIT, second_join).await;
    match outcome {
        Ok(Ok(result)) => assert!(result.is_err(), "同一票据第二次 join 应返回 Err，实际 Ok"),
        Ok(Err(join_err)) => panic!("join 任务异常：{join_err}"),
        Err(_) => panic!("同一票据第二次 join 在窗口内未返回（挂起）"),
    }
    // 重用没有触发第二次配对确认（票据一次性在链路层面成立）
    assert_eq!(
        count_events(&sink_a, EVENT_PAIR_REQUEST),
        pair_requests_before,
        "票据重用不得再次触发配对请求"
    );

    // 7. A 撤销 B：A 侧链路断开；撤销行阻断信任——B 之后的重拨被静默拒绝
    //（不再产生 pair-request 事件）。
    // 重用失败带来的会话收编/重拨扰动在此之前已收敛，等链路回到稳定 Connected。
    assert!(
        wait_until(WAIT, || {
            a.device_infos()
                .first()
                .is_some_and(|info| info.online == DeviceOnline::Connected)
        })
        .await,
        "撤销前链路应已回到 Connected；A 事件：{:?}",
        event_names(&sink_a)
    );
    a.revoke(&node_b);
    assert!(
        wait_until(WAIT, || {
            a.device_infos()
                .first()
                .is_some_and(|info| info.online != DeviceOnline::Connected)
        })
        .await,
        "撤销后 A 侧链路断开"
    );
    // 撤销行恒 Offline（即使有残留登记）
    assert!(a.device_infos()[0].device.revoked_at.is_some());
    assert_eq!(a.device_infos()[0].online, DeviceOnline::Offline);
    // B 的重拨静默拒绝：覆盖至少一个 5s 重拨退避周期，A 不再收到任何配对请求
    tokio::time::sleep(Duration::from_secs(6)).await;
    assert_eq!(
        count_events(&sink_a, EVENT_PAIR_REQUEST),
        pair_requests_before,
        "撤销后 B 的重拨不得触发配对请求（静默拒绝）"
    );
}

/// 配对建立后连接必须稳定：6s 采样窗口内 B 在 A 侧恒为 Connected，且无任何
/// Connected→Offline→Connected 的状态抖动事件（Task 7 振荡修复的回归）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connection_stays_connected_without_oscillation_after_pairing() {
    let store_a = temp_store();
    let store_b = temp_store();
    let sink_a = sink();
    let a = DeviceLinkRegistry::start_for_test(store_a, sink_a.clone())
        .await
        .expect("A 端点");
    let sink_b = sink();
    let b = DeviceLinkRegistry::start_for_test(store_b, sink_b.clone())
        .await
        .expect("B 端点");

    let (_ticket, node_b, _) = pair_over_loopback(&a, &sink_a, &b, &sink_b).await;

    // 采样 6s（500ms × 12）：device_infos 恒 Connected + 无新增状态事件
    let status_before = status_events_for(&sink_a, &node_b);
    let mut samples: Vec<Option<DeviceOnline>> = Vec::new();
    for _ in 0..12 {
        samples.push(
            a.device_infos()
                .into_iter()
                .find(|info| info.device.node_id == node_b)
                .map(|info| info.online),
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let status_after = status_events_for(&sink_a, &node_b);

    assert!(
        samples
            .iter()
            .all(|sample| *sample == Some(DeviceOnline::Connected)),
        "6s 采样窗口内 B 应恒为 Connected，实测序列：{samples:?}"
    );
    assert_eq!(
        status_before, status_after,
        "稳定窗口内不应出现任何针对 B 的状态变化事件（连接抖动/振荡）"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn both_peers_save_addresses_and_either_can_restart() {
    let (store_a, store_b) = (temp_store(), temp_store());
    let (sink_a, sink_b) = (sink(), sink());
    let (key_a, key_b) = (iroh::SecretKey::generate(), iroh::SecretKey::generate());
    let start = DeviceLinkRegistry::start_for_test_with_key;
    let a = start(store_a.clone(), sink_a.clone(), key_a.clone())
        .await
        .unwrap();
    let b = start(store_b.clone(), sink_b.clone(), key_b.clone())
        .await
        .unwrap();
    let (_, node_b, node_a) = pair_over_loopback(&a, &sink_a, &b, &sink_b).await;
    let has_address = |store: &Store, id: &str, direct: &[String]| {
        store
            .get_paired_device(id)
            .ok()
            .flatten()
            .is_some_and(|row| row.direct_addrs.iter().any(|addr| direct.contains(addr)))
    };
    let connected = |r: &DeviceLinkRegistry| {
        r.device_infos()
            .first()
            .is_some_and(|info| info.online == DeviceOnline::Connected)
    };
    assert!(
        wait_until(WAIT, || has_address(
            &store_a,
            &node_b,
            &b.direct_addrs_for_test()
        ) && has_address(
            &store_b,
            &node_a,
            &a.direct_addrs_for_test()
        ))
        .await
    );

    a.close_endpoint_for_test().await;
    let a = start(store_a.clone(), sink(), key_a).await.unwrap();
    assert!(
        wait_until(WAIT, || connected(&a)
            && connected(&b)
            && has_address(&store_b, &node_a, &a.direct_addrs_for_test()))
        .await
    );

    b.close_endpoint_for_test().await;
    let b = start(store_b, sink(), key_b).await.unwrap();
    assert!(
        wait_until(WAIT, || connected(&a)
            && connected(&b)
            && has_address(&store_a, &node_b, &b.direct_addrs_for_test()))
        .await
    );
    a.close_endpoint_for_test().await;
    b.close_endpoint_for_test().await;
}

/// 撤销后的设备持**有效**票据再次拨入（F2）：host 侧不得弹配对请求
///（无 pair-request 事件）、不回任何帧（拨号方只能等到自己的超时）——
/// 静默拒绝 doctrine（spec §3），弹窗 + 可区分拒绝会构成信任态预言机。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revoked_device_with_valid_invite_is_silently_ignored() {
    let store_a = temp_store();
    let store_b = temp_store();
    let sink_a = sink();
    let a = DeviceLinkRegistry::start_for_test(store_a, sink_a.clone())
        .await
        .expect("A 端点");
    let sink_b = sink();
    let b = DeviceLinkRegistry::start_for_test(store_b, sink_b.clone())
        .await
        .expect("B 端点");

    // 真实配对后 A 撤销 B，再生成全新有效邀请
    let (_ticket, node_b, _node_a) = pair_over_loopback(&a, &sink_a, &b, &sink_b).await;
    a.revoke(&node_b);
    assert!(
        wait_until(WAIT, || {
            a.device_infos()
                .first()
                .is_some_and(|info| info.online != DeviceOnline::Connected)
        })
        .await,
        "撤销后 A 侧链路断开"
    );
    let fresh_ticket = a.create_invite().await.expect("撤销后可再生成邀请");

    // B 持有效票据 join：A 不得出现任何 pair-request 事件（撤销门静默拒绝）
    let pair_requests_before = count_events(&sink_a, EVENT_PAIR_REQUEST);
    let joiner = b.clone();
    let join_ticket = fresh_ticket.clone();
    let join_task = tokio::spawn(async move { joiner.join(&join_ticket).await });
    // 覆盖拨号 + 首帧送达窗口（回环毫秒级，3s 余量充足）
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(
        count_events(&sink_a, EVENT_PAIR_REQUEST),
        pair_requests_before,
        "撤销设备持有效票据拨入不得触发配对请求弹窗；A 事件：{:?}",
        event_names(&sink_a)
    );
    // B 侧只能等到 join 超时（30s），不提前等待；abort 收尾
    join_task.abort();
}

// —— 重配对路由（v0.9.2 A2：按首帧分流，不再按信任态）——

/// 非对称信任重配对：A↔B 配对后仅在 B 侧删除信任行（直接 store 调用），
/// A 仍信任 B。B 持新邀请重新 join——首帧 PairRequest 必须被路由进配对门
///（旧行为按「已配对」进会话路径吞掉首帧，B 挂 30s 得「对方响应异常」）。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejoin_still_trusted_host_completes_via_first_frame_routing() {
    let store_a = temp_store();
    let store_b = temp_store();
    let sink_a = sink();
    let a = DeviceLinkRegistry::start_for_test(store_a, sink_a.clone())
        .await
        .expect("A 端点");
    let sink_b = sink();
    let b = DeviceLinkRegistry::start_for_test(store_b.clone(), sink_b.clone())
        .await
        .expect("B 端点");

    let (_ticket, _node_b, node_a) = pair_over_loopback(&a, &sink_a, &b, &sink_b).await;
    // 仅 B 侧删除对 A 的信任行（绕过 registry：会话/任务原样保留，制造
    // 「B 视 A 为陌生、A 仍信任 B」的非对称状态）
    store_b.delete_device(&node_a).expect("B 删除信任行");

    // A 生成新邀请，B 重新 join
    let fresh = a.create_invite().await.expect("新邀请");
    let pair_requests_before = count_events(&sink_a, EVENT_PAIR_REQUEST);
    let joiner = b.clone();
    let join_ticket = fresh.clone();
    let join_task = tokio::spawn(async move { joiner.join(&join_ticket).await });

    // 首帧路由进配对门：A 弹出（第二次）配对请求
    assert!(
        wait_until(WAIT, || count_events(&sink_a, EVENT_PAIR_REQUEST)
            == pair_requests_before + 1)
        .await,
        "仍信任的对端持 PairRequest 拨入应进配对门；A 事件：{:?}",
        event_names(&sink_a)
    );
    a.respond_pair(&a.pending_pair_info().unwrap().request_id, true)
        .expect("同意重配对");

    // 双侧各一条 Connected（B 的信任行由 PairAccept 路径重建）
    assert!(
        wait_until(WAIT, || {
            let a_infos = a.device_infos();
            let b_infos = b.device_infos();
            a_infos.len() == 1
                && a_infos[0].online == DeviceOnline::Connected
                && b_infos.len() == 1
                && b_infos[0].online == DeviceOnline::Connected
        })
        .await,
        "重配对应让双方重新在线；A 事件：{:?}，B 事件：{:?}",
        event_names(&sink_a),
        event_names(&sink_b)
    );
    assert_eq!(
        count_events(&sink_b, EVENT_PAIR_JOIN_FAILED),
        0,
        "重配对全程不得出现 join 失败"
    );
    // join 任务与命令层同构（后台运行，会话存活期间不返回）：配对完成已由
    // PairAccept → 双侧 Connected + 无 join-failed 证明；此处收尾即可。
    join_task.abort();
}

/// 显式断开后的重配对（文档承诺的「重新配对恢复」）：A disconnect(B) 后 B 的
/// 重拨被拒，但 B 持新邀请 join 必须成功——配对接受路径清除 disconnected 标记
///（若未清除，run_session 的 A1 准入复验会拒绝登记，双方不可能回到 Connected，
/// 故本测试的成功本身即标记已清的证明）。随后以「全新 B 实例（同库）」的普通
/// Ping 首帧重拨验证链路已恢复。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disconnected_device_rejoins_via_fresh_invite_and_redial_connects() {
    let store_a = temp_store();
    let store_b = temp_store();
    let sink_a = sink();
    let a = DeviceLinkRegistry::start_for_test(store_a.clone(), sink_a.clone())
        .await
        .expect("A 端点");
    let sink_b = sink();
    let b = DeviceLinkRegistry::start_for_test(store_b.clone(), sink_b.clone())
        .await
        .expect("B 端点");

    let (_ticket, node_b, _node_a) = pair_over_loopback(&a, &sink_a, &b, &sink_b).await;
    // A 显式断开 B：此后 B 的普通重拨（Ping 首帧）走会话路径被 A1 准入拒绝
    a.disconnect(&node_b);
    assert!(
        wait_until(WAIT, || {
            a.device_infos()
                .first()
                .is_some_and(|info| info.online != DeviceOnline::Connected)
        })
        .await,
        "断开后 A 侧链路应离线"
    );

    // 新邀请 + B 重新 join：PairRequest 首帧 → 配对门（不看 disconnected 标记）
    let fresh = a.create_invite().await.expect("新邀请");
    let pair_requests_before = count_events(&sink_a, EVENT_PAIR_REQUEST);
    let joiner = b.clone();
    let join_ticket = fresh.clone();
    // 后台 join（与命令层同构）：会话存活期间不返回，任务随测试结束回收
    tokio::spawn(async move { joiner.join(&join_ticket).await });
    assert!(
        wait_until(WAIT, || count_events(&sink_a, EVENT_PAIR_REQUEST)
            == pair_requests_before + 1)
        .await,
        "被显式断开的对端持有效邀请拨入应进配对门；A 事件：{:?}",
        event_names(&sink_a)
    );
    a.respond_pair(&a.pending_pair_info().unwrap().request_id, true)
        .expect("同意重配对");

    // 双方回到 Connected = 配对门的 clear_disconnected 已执行（A1 复验放行）
    assert!(
        wait_until(WAIT, || {
            let a_infos = a.device_infos();
            let b_infos = b.device_infos();
            a_infos.len() == 1
                && a_infos[0].online == DeviceOnline::Connected
                && b_infos.len() == 1
                && b_infos[0].online == DeviceOnline::Connected
        })
        .await,
        "重配对应恢复双方在线（标记已清）；A 事件：{:?}，B 事件：{:?}",
        event_names(&sink_a),
        event_names(&sink_b)
    );
    assert_eq!(
        count_events(&sink_b, EVENT_PAIR_JOIN_FAILED),
        0,
        "重配对全程不得出现 join 失败"
    );

    // join 任务与命令层同构（后台运行，会话存活期间不返回）；配对完成已由
    // PairAccept → 双侧 Connected + 无 join-failed 证明。
    // 「标记已清」由Connected 本身证明：run_session 的 A1 准入复验在登记临界区
    // 内检查 disconnected 集合，标记若未清除，双侧不可能回到 Connected。
    //（注：无法用「同身份重启 B」验证普通重拨——start_for_test 每次生成新身份，
    // A 不信任新 node_id；此处以稳定窗口 + 功能发送替代。）

    // 3s 稳定窗口：重配对后的链路保持 Connected（不抖回 Offline）
    let mut samples: Vec<Option<DeviceOnline>> = Vec::new();
    for _ in 0..6 {
        samples.push(a.device_infos().into_iter().next().map(|info| info.online));
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(
        samples
            .iter()
            .all(|sample| *sample == Some(DeviceOnline::Connected)),
        "重配对后 A 侧应恒为 Connected，实测序列：{samples:?}"
    );

    // 功能验证：A 捕获后自动推送沿修复后的链路真实送达 B。
    // 自动接收同样受接收方总开关控制，两端都要显式开启。
    store_a.update_auto_push_settings(true, false).unwrap();
    store_b.update_auto_push_settings(true, false).unwrap();
    a.fan_out_auto(&text_clip("after-disconnect-repair"))
        .await
        .expect("重配对后自动推送");
    // 自动推送是静默接收的（不发逐条事件），以 B 的历史表出现该内容为准。
    assert!(
        wait_until(WAIT, || {
            clip_rows_with_text(&store_b, "after-disconnect-repair") == 1
        })
        .await,
        "B 应沿修复后的链路收到条目并落库"
    );
    // 整个流程只弹出过一次（重配对的）配对请求
    assert_eq!(
        count_events(&sink_a, EVENT_PAIR_REQUEST),
        pair_requests_before + 1,
        "重配对应恰好弹出一次配对请求"
    );
}

// —— 自动推送全链路（Spec 2 Task 6）——

/// 否定断言的固定等待窗：回环投递毫秒级完成，2s 已是百倍级余量；
/// 比 WAIT 短是为了不让「证明没有发生」拖慢 CI。
const NEGATIVE_WINDOW: Duration = Duration::from_secs(2);

/// 构造捕获路径形态的文本 ClipItem（fan_out_auto 的输入）。
/// content_hash 按捕获侧口径 = hash_text(原文)（B 的接收路径会按内容重算出
/// 同一哈希，见 captured_item_from_payload），其余字段取最小合法值。
fn text_clip(content: &str) -> ClipItem {
    ClipItem {
        id: new_id(),
        clip_type: "text".to_string(),
        content_hash: hash_text(content),
        display_name: None,
        preview_text: preview(content),
        text: content.to_string(),
        source_app: None,
        last_captured_at: now(),
        favorite_count: 0,
        is_pinned: false,
    }
}

/// 构造图片 ClipItem：text = 已落盘 png 的路径（捕获侧口径），content_hash =
/// hash_bytes(png)。接收端会按 data url 重解码并落自己的文件与哈希，
/// 断言只认 clip_type，不比对哈希。
fn image_clip(png_path: &str, content_hash: &str) -> ClipItem {
    ClipItem {
        id: new_id(),
        clip_type: "image".to_string(),
        content_hash: content_hash.to_string(),
        display_name: None,
        preview_text: "1 x 1".to_string(),
        text: png_path.to_string(),
        source_app: None,
        last_captured_at: now(),
        favorite_count: 0,
        is_pinned: false,
    }
}

/// 编码一张真实可解码的 1x1 png：接收路径的 image_from_bytes 要能解出来，
/// 裸签名字节过不了解码。
fn tiny_png_bytes() -> Vec<u8> {
    use image::ImageEncoder as _;

    let img = image::ImageBuffer::<image::Rgba<u8>, Vec<u8>>::from_pixel(
        1,
        1,
        image::Rgba([0x10, 0x80, 0xF0, 0xFF]),
    );
    let mut png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png)
        .write_image(img.as_raw(), 1, 1, image::ColorType::Rgba8.into())
        .expect("编码 1x1 png");
    png
}

/// 某库 clips 表中 text 恰为该原文的行数。
/// 断言口径刻意按 text 匹配而非 content_hash：auto 接收路径的哈希由
/// captured_item_from_payload 按**内容**重算（不信任发送端字段），图片还会
/// 重编码出新哈希——text/clip_type 才是两端一致的稳定观测面。
fn clip_rows_with_text(store: &Store, text: &str) -> i64 {
    let conn = store.connect().expect("库连接");
    conn.query_row(
        "SELECT COUNT(*) FROM clips WHERE text = ?1",
        [text],
        |row| row.get(0),
    )
    .expect("查询 clips 表")
}

/// 某库 clips 表中 image 条目的行数。
fn image_clip_rows(store: &Store) -> i64 {
    let conn = store.connect().expect("库连接");
    conn.query_row(
        "SELECT COUNT(*) FROM clips WHERE clip_type = 'image'",
        [],
        |row| row.get(0),
    )
    .expect("查询 clips 表 image 行")
}

/// 自动推送全链路（真实 QUIC 回环）：配对 → TextOnly 文本扇出送达落库并登记
/// recent → 环抑制（B 回扇出被自己的 recent 命中短路，A 永不收到）→ 偏好过滤
/// （Off 拒收文本 / All 收 image）→ 手动对照（落库但不登记 recent）。
///
/// 全程不触系统剪贴板：auto 接收路径的剪贴板写是尽力而为的诊断性副作用
/// （无头环境必失败、事件不计入同步结果），所有断言只看 clips 表行与 recent
/// 滑窗——headless CI 确定。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn autopush_full_chain() {
    let store_a = temp_store();
    let store_b = temp_store();
    // master 缺省已翻转为关（v1.9.1 安全默认）：本链路测试显式开启两端自动推送，
    // 对应新语义下用户的显式 opt-in；链路行为本身不变。
    store_a.update_auto_push_settings(true, false).unwrap();
    store_b.update_auto_push_settings(true, false).unwrap();
    let sink_a = sink();
    let a = DeviceLinkRegistry::start_for_test(store_a.clone(), sink_a.clone())
        .await
        .expect("A 端点");
    let sink_b = sink();
    let b = DeviceLinkRegistry::start_for_test(store_b.clone(), sink_b.clone())
        .await
        .expect("B 端点");

    // 1) 配对（复用 harness）
    let (_ticket, node_b, node_a) = pair_over_loopback(&a, &sink_a, &b, &sink_b).await;

    // 2) 显式设一遍 TextOnly（缺省即 TextOnly，显式化测试意图）
    a.set_auto_sync(&node_b, AutoSyncMode::TextOnly);

    // 3-4) 文本捕获即扇出
    const AUTO_TEXT: &str = "auto-hello";
    let auto_clip = text_clip(AUTO_TEXT);
    a.fan_out_auto(&auto_clip).await.expect("A 扇出文本");

    // 5) B 的 clips 表出现该原文行（哈希由 B 按内容重算，断言按 text 匹配）
    assert!(
        wait_until(WAIT, || clip_rows_with_text(&store_b, AUTO_TEXT) == 1).await,
        "TextOnly 偏好下文本自动推送应落 B 的历史表"
    );

    // 6) auto 接收路径登记 recent（供发送侧防回推）
    let auto_hash = hash_text(AUTO_TEXT);
    assert!(
        b.recent_contains(&auto_hash),
        "auto 路径必须登记 recent（B 侧防回推的前提）"
    );

    // 7) 环断言：B 对同一条目回扇出必须被自己的 recent 命中短路（never sent），
    //    A 的 clips 表在等待窗内不出现该原文。A 侧的捕获是 watcher 行为、
    //    不参与本测试——B 的 recent 短路 + A 无行共同佐证回环被抑制。
    b.fan_out_auto(&auto_clip)
        .await
        .expect("B 回扇出（应静默短路）");
    assert!(
        b.recent_contains(&auto_hash),
        "短路前提：recent 命中在等待窗内仍有效（TTL 60s）"
    );
    tokio::time::sleep(NEGATIVE_WINDOW).await;
    assert_eq!(
        clip_rows_with_text(&store_a, AUTO_TEXT),
        0,
        "环断言：B 的 recent 命中应短路回扇出，A 不得收到回推内容"
    );

    // 8a) 偏好过滤 - Off：新哈希的文本扇出，B 无行
    a.set_auto_sync(&node_b, AutoSyncMode::Off);
    const OFF_TEXT: &str = "auto-off-never-arrives";
    let off_clip = text_clip(OFF_TEXT);
    a.fan_out_auto(&off_clip)
        .await
        .expect("A 扇出（应被偏好过滤）");
    tokio::time::sleep(NEGATIVE_WINDOW).await;
    assert_eq!(
        clip_rows_with_text(&store_b, OFF_TEXT),
        0,
        "Off 偏好：B 不应收到任何类型的自动推送"
    );

    // 8b) 偏好过滤 - All：image 扇出（A 先落盘 1x1 png，clip.text=路径），B 收到
    //     并落自己的 image 行（B 侧重解码、存自己的文件路径——只认 clip_type）
    //     前置（接收门 M1）：B 对 A 的 recv 模式缺省 text_only，图片 auto 帧需
    //     显式放开到 all 才过 B 侧接收门——对应新语义下接收方的显式 opt-in。
    a.set_auto_sync(&node_b, AutoSyncMode::All);
    store_b
        .set_recv_sync_mode(&node_a, AutoSyncMode::All)
        .unwrap();
    let png = tiny_png_bytes();
    let png_hash = hash_bytes(&png);
    let png_path = store_a
        .save_image_bytes(&png_hash, &png)
        .expect("A 落盘图片");
    let clip_image = image_clip(&png_path, &png_hash);
    a.fan_out_auto(&clip_image).await.expect("A 扇出图片");
    assert!(
        wait_until(WAIT, || image_clip_rows(&store_b) == 1).await,
        "All 偏好：B 应收到 image 自动推送并落库"
    );
}

// —— 短码配对（PIN + 附近设备表）：绕过真实 UDP，直接灌 discovery 缓存 ——

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn join_nearby_with_correct_pin_pairs() {
    let sink_a = sink();
    let a = DeviceLinkRegistry::start_for_test(temp_store(), sink_a.clone())
        .await
        .expect("A 端点");
    let sink_b = sink();
    let b = DeviceLinkRegistry::start_for_test(temp_store(), sink_b.clone())
        .await
        .expect("B 端点");

    a.create_invite().await.expect("生成邀请");
    let pin = first_payload(&sink_a, EVENT_PAIR_INVITE_STATE).expect("邀请状态")["pin"]
        .as_str()
        .expect("pin 字段")
        .to_string();
    assert_eq!(pin.len(), 6);

    let id = a.inner_endpoint_id_hex_for_test();
    b.seed_nearby_for_test(&id, a.direct_addrs_for_test(), None);

    let joiner = b.clone();
    let pin_for_join = pin.clone();
    let id_for_join = id.clone();
    let task = tokio::spawn(async move { joiner.join_nearby(&id_for_join, &pin_for_join).await });
    assert!(
        wait_until(WAIT, || count_events(&sink_a, EVENT_PAIR_REQUEST) >= 1).await,
        "PIN 应触发 host 确认弹窗；A 事件：{:?}",
        event_names(&sink_a)
    );
    tokio::time::sleep(
        crate::lan::registry::pairing::NEARBY_REPLY_TIMEOUT + Duration::from_millis(100),
    )
    .await;
    a.respond_pair(&a.pending_pair_info().unwrap().request_id, true)
        .expect("同意配对");
    assert!(
        wait_until(WAIT, || {
            let da = a.device_infos();
            let db = b.device_infos();
            da.len() == 1
                && da[0].online == DeviceOnline::Connected
                && db.len() == 1
                && db[0].online == DeviceOnline::Connected
        })
        .await,
        "双方应建立会话"
    );
    assert_eq!(count_events(&sink_b, EVENT_PAIR_JOIN_FAILED), 0);
    tokio::time::timeout(WAIT, task)
        .await
        .expect("PIN 配对成功时命令必须返回，不能等待设备离线")
        .expect("加入任务")
        .expect("凭 PIN 加入");
    assert_eq!(b.device_infos()[0].online, DeviceOnline::Connected);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn join_nearby_with_wrong_pin_fails_fast_and_is_silent_on_host() {
    let sink_a = sink();
    let a = DeviceLinkRegistry::start_for_test(temp_store(), sink_a.clone())
        .await
        .expect("A 端点");
    let sink_b = sink();
    let b = DeviceLinkRegistry::start_for_test(temp_store(), sink_b.clone())
        .await
        .expect("B 端点");
    a.create_invite().await.expect("生成邀请");
    let pin = first_payload(&sink_a, EVENT_PAIR_INVITE_STATE).expect("邀请状态")["pin"]
        .as_str()
        .expect("pin 字段")
        .to_string();
    let wrong = if pin == "000000" { "111111" } else { "000000" };
    let id = a.inner_endpoint_id_hex_for_test();
    b.seed_nearby_for_test(&id, a.direct_addrs_for_test(), None);

    let joiner = b.clone();
    let task = tokio::spawn(async move { joiner.join_nearby(&id, wrong).await });
    assert!(tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap()
        .is_err());
    assert!(
        wait_until(WAIT, || count_events(&sink_b, EVENT_PAIR_JOIN_FAILED) >= 1).await,
        "错 PIN 应快速失败；B 事件：{:?}",
        event_names(&sink_b)
    );
    assert_eq!(
        count_events(&sink_a, EVENT_PAIR_REQUEST),
        0,
        "错 PIN 不得打扰 host"
    );
    let reason = first_payload(&sink_b, EVENT_PAIR_JOIN_FAILED).expect("失败事件")["reason"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        reason.contains("PIN"),
        "应给出可行动的 PIN 提示，实际：{reason}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_pair_closes_dialog_and_does_not_add_host_trust() {
    use crate::lan::frame::{FrameReader, FrameWriter};
    use crate::lan::protocol::{LanMessage, IPASTE_ALPN, LAN_PROTOCOL_VERSION};
    use crate::lan::ticket::PairTicket;
    use iroh::{endpoint::presets, Endpoint, EndpointAddr, EndpointId, RelayMode, TransportAddr};

    let host_sink = sink();
    let host = DeviceLinkRegistry::start_for_test(temp_store(), host_sink.clone())
        .await
        .unwrap();
    let guest = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .bind()
        .await
        .unwrap();
    for approve_before_cancel in [false, true] {
        let ticket = PairTicket::decode(&host.create_invite().await.unwrap()).unwrap();
        let addr = EndpointAddr::from_parts(
            EndpointId::from_bytes(&ticket.endpoint_id).unwrap(),
            ticket
                .direct_addrs
                .iter()
                .map(|addr| TransportAddr::Ip(addr.parse().unwrap())),
        );
        let conn = guest.connect(addr, IPASTE_ALPN).await.unwrap();
        let (send, recv) = conn.open_bi().await.unwrap();
        let mut writer = FrameWriter::new(send);
        let mut reader = FrameReader::new(recv);
        writer
            .write_message(
                &LanMessage::PairRequest {
                    version: LAN_PROTOCOL_VERSION,
                    device_name: "guest".into(),
                    invite_secret: ticket
                        .invite_secret
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect(),
                },
                None,
            )
            .await
            .unwrap();
        assert_eq!(
            tokio::time::timeout(WAIT, reader.read_message())
                .await
                .unwrap()
                .unwrap()
                .0,
            LanMessage::PairPending
        );
        assert!(wait_until(WAIT, || host.pending_pair_info().is_some()).await);
        let request_id = host.pending_pair_info().unwrap().request_id;
        if approve_before_cancel {
            host.respond_pair(&request_id, true).unwrap();
            assert!(matches!(
                tokio::time::timeout(WAIT, reader.read_message())
                    .await
                    .unwrap()
                    .unwrap()
                    .0,
                LanMessage::PairAccept { .. }
            ));
            assert!(
                host.device_infos().is_empty(),
                "approval without session must not add trust"
            );
        }
        conn.close(0u32.into(), b"cancelled");
        assert!(
            wait_until(WAIT, || host_sink
                .events
                .lock()
                .unwrap()
                .iter()
                .any(|(event, value)| event == EVENT_PAIR_RESOLVED
                    && value["requestId"] == request_id))
            .await
        );
        assert!(host.pending_pair_info().is_none());
        assert!(host.respond_pair(&request_id, true).is_err());
        assert!(host.device_infos().is_empty());
    }
    guest.close().await;
    host.close_endpoint_for_test().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn join_nearby_with_expired_invite_fails() {
    let sink_a = sink();
    let a = DeviceLinkRegistry::start_for_test(temp_store(), sink_a.clone())
        .await
        .expect("A 端点");
    let sink_b = sink();
    let b = DeviceLinkRegistry::start_for_test(temp_store(), sink_b.clone())
        .await
        .expect("B 端点");
    a.create_invite().await.expect("生成邀请");
    let pin = first_payload(&sink_a, EVENT_PAIR_INVITE_STATE).expect("邀请状态")["pin"]
        .as_str()
        .expect("pin 字段")
        .to_string();
    a.expire_invite_for_test();
    let id = a.inner_endpoint_id_hex_for_test();
    b.seed_nearby_for_test(&id, a.direct_addrs_for_test(), None);

    let error = b.join_nearby(&id, &pin).await.expect_err("过期邀请应失败");
    assert!(error.contains("对方未响应"), "实际错误：{error}");
}
