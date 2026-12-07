import { onMounted, onUnmounted, ref } from "vue";
import { subscribe, type UnlistenFn } from "../platform/events";
import { ipasteApi } from "../lib/ipasteApi";
import { isTauri } from "../lib/env";
import { errorMessage } from "../lib/appError";
import {
  cleanTicketInput,
  isPinInput,
  PIN_ERROR_SENTINELS,
  sortDevices,
  TICKET_ERROR_SENTINELS,
  validateTicketInput,
} from "../lib/deviceDisplay";
import { IPASTE_EVENTS } from "../types/generated/events";
import type { AutoSyncMode } from "../types/generated/AutoSyncMode";
import type { DeviceInfo } from "../types/generated/DeviceInfo";
import type { NearbyDevice } from "../types/generated/NearbyDevice";
import type { NearbyDevicesChanged } from "../types/generated/NearbyDevicesChanged";
import type { PairInviteState } from "../types/generated/PairInviteState";
import type { PairJoinFailed } from "../types/generated/PairJoinFailed";
import type { PairRequested } from "../types/generated/PairRequested";
import type { PairResolved } from "../types/generated/PairResolved";

/**
 * 跨设备同步面板状态：设备列表 + 邀请/加入配对流 + 配对确认。
 * 仅在 lan-sync 窗口的组件 setup 内使用；非 Tauri 环境所有动作静默为空。
 */
export function useDeviceSync() {
  const devices = ref<DeviceInfo[]>([]);
  const inviteTicket = ref<string | null>(null);
  const inviteExpiresAt = ref<number | null>(null);
  const joinError = ref<string | null>(null);
  const pairRequest = ref<PairRequested | null>(null);
  // 配对应答命令失败（如 120s 自动拒绝后已无待确认请求）的透出通道（B2）。
  const pairError = ref<string | null>(null);
  // 初始/事件刷新的设备列表加载失败横幅（B4）：降级提示，不阻断任何订阅。
  const loadError = ref<string | null>(null);
  // 短码配对：附近设备列表 + host 侧 PIN + guest 侧选中目标与输入。
  const nearby = ref<NearbyDevice[]>([]);
  const invitePin = ref<string | null>(null);
  // 主机自身指纹（endpoint_id 前 8 hex）：邀请卡片双端人工核对（H2 防钓鱼）。
  const inviteFingerprint = ref<string | null>(null);
  const selectedEndpointId = ref<string | null>(null);
  const pinInput = ref("");

  const refresh = async () => {
    if (!isTauri) return;
    try {
      devices.value = sortDevices(await ipasteApi.deviceList());
      loadError.value = null;
    } catch (unknownError) {
      // 加载失败就地降级为横幅（不再向上抛出）：onMounted 的监听订阅、
      // 后续事件的恢复性刷新都不受阻断；成功后横幅自动清除。
      loadError.value = errorMessage(unknownError);
    }
  };

  const createInvite = async () => {
    joinError.value = null;
    invitePin.value = null;
    inviteFingerprint.value = null;
    inviteTicket.value = await ipasteApi.pairingCreateInvite();
    // 后端随后经 pairInviteState 事件推送权威 expiresAt / pin；这里先给 10 分钟兜底。
    inviteExpiresAt.value = Date.now() + 10 * 60 * 1000;
  };

  const cancelInvite = async () => {
    await ipasteApi.pairingCancelInvite();
    inviteTicket.value = null;
    inviteExpiresAt.value = null;
    invitePin.value = null;
    inviteFingerprint.value = null;
  };

  const join = async (raw: string) => {
    joinError.value = null;
    const error = validateTicketInput(raw);
    if (error) {
      joinError.value = TICKET_ERROR_SENTINELS[error];
      return;
    }
    try {
      await ipasteApi.pairingJoin(cleanTicketInput(raw));
    } catch (unknownError) {
      // 票据格式错误由命令直达报错；连接类失败走 pairJoinFailed 事件。
      joinError.value = errorMessage(unknownError);
    }
  };

  const refreshNearby = async () => {
    if (!isTauri) return;
    try {
      nearby.value = await ipasteApi.nearbyDevices();
    } catch (unknownError) {
      // 窗口重开的初始拉取失败只降级为空列表，不阻断事件订阅。
      console.warn("[ipaste] nearby_devices query failed:", unknownError);
    }
  };

  const joinNearby = async () => {
    joinError.value = null;
    if (!selectedEndpointId.value) {
      joinError.value = PIN_ERROR_SENTINELS.selectFirst;
      return;
    }
    if (!isPinInput(pinInput.value)) {
      joinError.value = PIN_ERROR_SENTINELS.invalid;
      return;
    }
    try {
      await ipasteApi.pairingJoinNearby(selectedEndpointId.value, pinInput.value);
    } catch (unknownError) {
      joinError.value = errorMessage(unknownError);
    }
  };

  let pairRevision = 0;
  const respondPair = (requestId: string, accept: boolean) => {
    if (pairRequest.value?.requestId !== requestId) return;
    const revision = ++pairRevision;
    pairRequest.value = null;
    pairError.value = null;
    void ipasteApi.pairingRespond(requestId, accept).catch((unknownError: unknown) => {
      // 应答命令失败（如 120s 自动拒绝后请求已不存在）：错误串就地上浮到
      // 面板配对区展示，而不是被 void 静默吞掉。
      if (revision === pairRevision) pairError.value = errorMessage(unknownError);
    });
  };

  const refreshPair = async () => {
    const revision = ++pairRevision;
    try {
      const pending = await ipasteApi.pairingPending();
      if (revision === pairRevision) pairRequest.value = pending;
    } catch (unknownError) {
      console.warn("[ipaste] pairing_pending query failed:", unknownError);
    }
  };

  const disconnect = (nodeId: string) => ipasteApi.deviceDisconnect(nodeId).then(refresh);
  const revoke = (nodeId: string) => ipasteApi.deviceRevoke(nodeId).then(refresh);
  const remove = (nodeId: string) => ipasteApi.deviceDelete(nodeId).then(refresh);
  const setAutoSync = (nodeId: string, mode: AutoSyncMode) =>
    ipasteApi.deviceSetAutoSync(nodeId, mode).then(refresh);

  let unlistenFns: UnlistenFn[] = [];
  onMounted(async () => {
    if (!isTauri) return;
    // 初始列表失败已降级为 loadError 横幅（refresh 内部捕获），此处不再让
    // 异常中断 onMounted——五种事件监听必须无条件注册（B4）。
    await refresh();
    await refreshNearby();
    // 逐个类型化订阅；refresh 之外的回调直接消费生成的 payload 类型。
    unlistenFns.push(await subscribe(IPASTE_EVENTS.deviceListChanged, () => void refresh()));
    unlistenFns.push(await subscribe(IPASTE_EVENTS.deviceStatusChanged, () => void refresh()));
    unlistenFns.push(
      await subscribe<PairInviteState>(IPASTE_EVENTS.pairInviteState, (invite) => {
        // 票据被后端作废/过期时（ticket = null）同步清空本地邀请态。
        inviteTicket.value = invite.ticket;
        inviteExpiresAt.value = invite.expiresAt;
        invitePin.value = invite.pin;
        inviteFingerprint.value = invite.fingerprint ?? null;
      }),
    );
    unlistenFns.push(
      await subscribe<NearbyDevicesChanged>(IPASTE_EVENTS.nearbyDevices, (payload) => {
        nearby.value = payload.devices;
        // 设备 TTL 过期消失时清掉已失效的选中目标，避免对幽灵设备发起配对。
        if (
          selectedEndpointId.value
          && !payload.devices.some((d) => d.endpointId === selectedEndpointId.value)
        ) {
          selectedEndpointId.value = null;
        }
      }),
    );
    unlistenFns.push(
      await subscribe<PairResolved>(IPASTE_EVENTS.pairResolved, ({ requestId }) => {
        if (pairRequest.value?.requestId === requestId) pairRequest.value = null;
        void refreshPair();
      }),
    );
    unlistenFns.push(
      await subscribe<PairRequested>(IPASTE_EVENTS.pairRequest, () => {
        // 新请求到达时清除上一轮应答的残留错误（B2）。
        pairError.value = null;
        void refreshPair();
      }),
    );
    unlistenFns.push(
      await subscribe<PairJoinFailed>(IPASTE_EVENTS.pairJoinFailed, (failed) => {
        // 后端 reason 为原始字符串，面板原样展示（不做映射）。
        joinError.value = failed.reason;
      }),
    );
    // 面板重开时恢复后端尚未超时作废的待确认配对请求（B1b）：lan-sync 窗口
    // 是瞬态窗，请求到达时窗口多半已重建；120s 时限仍由后端权威掌控。
    await refreshPair();
  });
  onUnmounted(() => {
    pairRevision += 1;
    unlistenFns.forEach((fn) => fn());
    unlistenFns = [];
  });

  return {
    devices,
    inviteTicket,
    inviteExpiresAt,
    joinError,
    pairRequest,
    pairError,
    loadError,
    nearby,
    invitePin,
    inviteFingerprint,
    selectedEndpointId,
    pinInput,
    refresh,
    refreshNearby,
    createInvite,
    cancelInvite,
    join,
    joinNearby,
    respondPair,
    disconnect,
    revoke,
    remove,
    setAutoSync,
  };
}
