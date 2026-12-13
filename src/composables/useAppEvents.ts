import { subscribe } from "../platform/events";
import { isTauri } from "../lib/env";
import { ipasteApi } from "../lib/ipasteApi";
import { IPASTE_EVENTS } from "../types/generated/events";
import { t } from "../i18n";
import type { I18nKey } from "../i18n";
import { useUiStore } from "../stores/uiStore";
import { useSettingsStore } from "../stores/settingsStore";
import { useAutomationStore } from "../stores/automationStore";
import type { useIpasteStore } from "../stores/ipasteStore";
import type {
  AppendCopyChangedEvent,
  AutomationRunFinishedEvent,
  AutomationRunStartedEvent,
  CapturedEvent,
  ClipQrDetected,
  ClipUpdatedEvent,
  ListeningChangedEvent,
  SettingsChangedEvent,
} from "../types";
import type { DeviceClipReceived } from "../types/generated/DeviceClipReceived";
import type { DeviceClipReceiveFailed } from "../types/generated/DeviceClipReceiveFailed";
import type { DeviceCategoryReceived } from "../types/generated/DeviceCategoryReceived";
import type { PairRequested } from "../types/generated/PairRequested";

type IpasteStore = ReturnType<typeof useIpasteStore>;

/**
 * 主窗口的全局事件接线（原 ipasteStore.bindEvents + store 底部的 automation 事件块）。
 * 搬家逻辑零改动：数据写回仍经 store 的 refs/actions；automation 事件直接操作
 * store 的 automations/closePanelRequested。
 */
export async function useAppEvents(store: IpasteStore): Promise<void> {
  if (!isTauri) return;

  const ui = useUiStore();
  const settings = useSettingsStore();
  const automation = useAutomationStore();

  // 面板可见性跟踪：隐藏期间跳过事件驱动的列表更新（捕获/条目变更/同步
  // 刷新）——隐藏的 webview 不需要为每条剪贴板事件跑响应式更新；面板重新
  // 显示时 panelVisibilityChanged 里的 store.load() 会整页重取，数据不丢。
  // 首个事件到来前保持 true（保守：宁可多更新也不漏）。
  let panelVisible = true;

  await subscribe<CapturedEvent>(IPASTE_EVENTS.clipboardCaptured, (payload) => {
    if (!panelVisible) return;
    store.applyCaptured(payload);
  });

  // 二维码摘要仅驻留内存、不随 store.load() 重载，面板隐藏期间捕获的图片同样需要写入，
  // 否则用户呼出面板时看不到后台扫描产生的卡片角标。
  await subscribe<ClipQrDetected>(IPASTE_EVENTS.clipQrDetected, (payload) => {
    store.applyClipQrDetected(payload);
  });

  await subscribe<ListeningChangedEvent>(IPASTE_EVENTS.listeningChanged, (payload) => {
    store.isListening = payload.isListening;
  });

  await subscribe<AppendCopyChangedEvent>(IPASTE_EVENTS.appendCopyChanged, (payload) => {
    store.isAppendCopyEnabled = payload.isEnabled;
  });

  await subscribe<ClipUpdatedEvent>(IPASTE_EVENTS.clipUpdated, (payload) => {
    if (!panelVisible) return;
    store.applyClipUpdate(payload);
  });

  await subscribe<SettingsChangedEvent>(IPASTE_EVENTS.settingsChanged, (payload) => {
    settings.applySettings(payload.settings);
  });

  await subscribe<{ visible: boolean }>(IPASTE_EVENTS.panelVisibilityChanged, (payload) => {
    panelVisible = payload.visible;
    if (payload.visible) {
      // 每次面板显示时刷新快照：LAN 同步收到的条目/分类在面板隐藏期间落库，
      // 若事件驱动的刷新错过（如 webview 重建），这里兜底保证数据可见。
      void store.load();
      store.activatePanelDefault();
    }
  });

  // 捕获失败此前是死事件（Rust 发、无人听）：保留排障信号但不打扰 UI。
  await subscribe<{ message?: string }>(IPASTE_EVENTS.captureError, (payload) => {
    console.warn("[ipaste] clipboard capture error:", payload);
  });

  // 截图 OCR 预检失败（权限/资源/平台）：设置窗由 Rust 侧直达对应 Tab，这里补 toast
  await subscribe<{ code: string }>(IPASTE_EVENTS.ocrScreenshotError, (payload) => {
    const keyByCode: Record<string, I18nKey> = {
      screenRecordingPermission: "ocrScreenshot.errorScreenRecordingPermission",
      ocrModelMissing: "ocrScreenshot.errorOcrModelMissing",
      ocrUnsupported: "ocrScreenshot.errorOcrUnsupported",
      screenCaptureFailed: "ocrScreenshot.errorScreenCaptureFailed",
      ocrCloudKeyMissing: "ocrScreenshot.errorOcrCloudKeyMissing",
    };
    ui.pushToast(t(keyByCode[payload.code] ?? "ocrScreenshot.recognizeFailed"));
  });

  await subscribe<AutomationRunStartedEvent>(IPASTE_EVENTS.automationRunStarted, (payload) => {
    const { automationId, runId, startedAt } = payload;
    const action = automation.automations.find((entry) => entry.id === automationId);
    if (action) {
      action.lastRun = { id: runId, status: "running", startedAt, finishedAt: null, exitCode: null, durationMs: null };
    }
  });
  // 运行输出事件（EVENT_AUTOMATION_RUN_OUTPUT）不在前端累积：详情面板按
  // runId 从后端读已截断的日志，前端逐 chunk 拼接只会在内存里堆出无界副本
  //（此前每个 run 最多驻留 400KB 且运行结束后从不清理）。
  await subscribe<AutomationRunFinishedEvent>(IPASTE_EVENTS.automationRunFinished, (payload) => {
    const { automationId, status, exitCode, finishedAt } = payload;
    const action = automation.automations.find((entry) => entry.id === automationId);
    if (action?.lastRun) {
      action.lastRun = { ...action.lastRun, status, exitCode: exitCode ?? null, finishedAt };
    }
    if (action?.closePanelOnSuccess && status === "success") {
      store.closePanelRequested = true;
    }
  });

  // Batch content events are coalesced, but an event during a load still needs
  // a follow-up snapshot: it may have committed after the in-flight query.
  let deviceSyncReloadTimer: number | null = null;
  let deviceSyncLoading = false;
  let deviceSyncDirty = false;

  function scheduleDeviceSyncReload() {
    deviceSyncDirty = true;
    if (deviceSyncReloadTimer !== null || deviceSyncLoading) return;
    deviceSyncReloadTimer = window.setTimeout(() => {
      deviceSyncReloadTimer = null;
      deviceSyncDirty = false;
      deviceSyncLoading = true;
      void store.load().finally(() => {
        deviceSyncLoading = false;
        if (deviceSyncDirty) scheduleDeviceSyncReload();
      });
    }, 250);
  }

  await subscribe(IPASTE_EVENTS.deviceContentChanged, scheduleDeviceSyncReload);

  await subscribe<DeviceClipReceived>(IPASTE_EVENTS.deviceClipReceived, () => {
    ui.pushToast(t("deviceSync.clipReceived"));
  });

  await subscribe<DeviceCategoryReceived>(IPASTE_EVENTS.deviceCategoryReceived, () => {
    ui.pushToast(t("deviceSync.categoryReceived"));
  });

  // 跨设备接收失败（含 auto 剪贴板写失败诊断）：仅 console.warn 静默记录——
  // 无头/锁屏场景的噪音不该用 toast 打扰用户，失败细节留日志排查。
  await subscribe<DeviceClipReceiveFailed>(IPASTE_EVENTS.deviceClipReceiveFailed, (payload) => {
    console.warn("[ipaste] device clip receive failed:", payload);
  });

  // 配对请求可见性兜底（v0.9.2）：唯一的 ipaste://pair-request 弹窗逻辑在
  // 瞬态的 lan-sync 窗口里，窗口关闭时请求完全不可见，120s 后端自动拒绝会让
  // 对端误以为被拒。主窗口常驻监听：拉起设备管理窗（含恢复待确认请求）并
  // toast 提示用户前去确认。
  await subscribe<PairRequested>(IPASTE_EVENTS.pairRequest, (payload) => {
    void ipasteApi.openLanSync().catch((error: unknown) => {
      console.warn("[ipaste] open lan-sync window failed:", error);
    });
    ui.pushToast(t("deviceSync.pair.incoming", { name: payload.deviceName }));
  });
}
