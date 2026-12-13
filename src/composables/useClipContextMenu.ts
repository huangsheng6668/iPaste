import { ref } from "vue";
import { t } from "../i18n";
import { contextItemKey, originalClipId } from "../lib/clipKeys";
import { sendTargets as buildSendTargets, SEND_TARGET_ALL, type SendTarget } from "../lib/deviceDisplay";
import { isTauri } from "../lib/env";
import { ipasteApi, type LanClipSource } from "../lib/ipasteApi";
import { showError, useUiStore } from "../stores/uiStore";
import { useCategoryStore } from "../stores/categoryStore";
import { useCloudSyncStore } from "../stores/cloudSyncStore";
import { buildQrCategoryDisplayName, isOpenableQrCode } from "../stores/lib/qrDisplay";
import type { useIpasteStore } from "../stores/ipasteStore";
import type { ClipViewItem, QrCodeItem } from "../types";
import { useTwoStepConfirm } from "./useTwoStepConfirm";

type IpasteStore = ReturnType<typeof useIpasteStore>;

type ClipContextMenuOptions = {
  onStartRename: (item: ClipViewItem) => void | Promise<void>;
  onOpenViewer?: (item: ClipViewItem) => void | Promise<void>;
  /** 菜单动作执行前的全量浮层关闭（quick preview、分类栏）；缺省回落到菜单自身 close()。 */
  onFullClose?: () => void;
};

const CATEGORY_COLORS = ["#0D9488", "#2563EB", "#7C3AED", "#D97706", "#DC2626", "#475569"];

/**
 * 剪贴卡片右键菜单（含“移动到分类”“发送到设备”两个子菜单）的开关状态与业务动作
 * （原 App.vue context menu 段）。「发送到」目标列表（sendTargetList）在右键打开
 * 与子菜单展开时按需拉取。定位（positionContextMenu/positionMoveSubmenu/
 * positionSendSubmenu 与元素 ref）由 ClipContextMenu.vue 负责：组件 watch
 * contextMenu/showMoveSubmenu/showSendSubmenu prop 触发。全量浮层关闭（quick preview、
 * 分类栏）仍由 App.vue 的 closeFloatingLayers 编排。
 */
export function useClipContextMenu(store: IpasteStore, options: ClipContextMenuOptions) {
  const category = useCategoryStore();
  const sync = useCloudSyncStore();
  const ui = useUiStore();
  const contextMenu = ref<{ item: ClipViewItem; index: number; x: number; y: number } | null>(null);
  const showMoveSubmenu = ref(false);
  const showSendSubmenu = ref(false);
  const showQrSaveSubmenu = ref(false);
  const contextQrCodes = ref<QrCodeItem[]>([]);
  const isScanningContextQr = ref(false);
  const pendingOpenQrCode = ref<QrCodeItem | null>(null);
  const pendingDeleteContextKey = ref<string | null>(null);
  // Backspace 两击删除确认状态机（timeoutMs=null：不自动复位，由任意其他
  // 按键/选卡/开菜单显式复位，行为与原先裸 ref 一致）。外部（usePanelKeyboard/
  // App.vue）继续以 pendingDeleteByKey ref 形式读写 confirmingKey。
  const deleteConfirm = useTwoStepConfirm(null);
  const pendingDeleteByKey = deleteConfirm.confirmingKey;
  const editingCategoryId = ref<string | null>(null);
  let moveSubmenuCloseTimer: number | null = null;
  let sendSubmenuCloseTimer: number | null = null;
  let qrSaveSubmenuCloseTimer: number | null = null;
  let qrScanSeq = 0;

  // —— 「发送到」目标列表（瞬态：右键与悬停展开时拉取，不做持久事件订阅）——
  const sendTargetList = ref<SendTarget[]>([]);

  function isScannableImageItem(item: ClipViewItem): boolean {
    if (item.clipType !== "image") return false;
    const trimmed = item.text.trim();
    if (!trimmed) return false;
    return !trimmed.toLowerCase().startsWith("data:");
  }

  async function scanContextQr(item: ClipViewItem) {
    const seq = ++qrScanSeq;
    contextQrCodes.value = [];
    closeQrSaveSubmenu();
    if (!isScannableImageItem(item)) {
      isScanningContextQr.value = false;
      return;
    }

    isScanningContextQr.value = true;
    const targetKey = contextItemKey(item);
    try {
      const result = await ipasteApi.detectImageQrCodes(item.text.trim());
      if (
        seq !== qrScanSeq
        || !contextMenu.value
        || contextItemKey(contextMenu.value.item) !== targetKey
      ) {
        return;
      }
      contextQrCodes.value = result.codes;
      store.setClipQrSummaryFromResult(originalClipId(item), result.codes);
    } catch {
      // 右键自动探测失败不弹 toast 打扰用户，按无二维码处理
    } finally {
      if (seq === qrScanSeq) {
        isScanningContextQr.value = false;
      }
    }
  }

  async function refreshSendTargets() {
    if (!isTauri) return;
    try {
      sendTargetList.value = buildSendTargets(await ipasteApi.deviceList());
    } catch {
      // 拉取失败保留上次列表；空列表时子菜单回退「暂无在线设备」提示。
    }
  }

  function openFallbackContextMenu(payload: { item: ClipViewItem; index: number; x: number; y: number }) {
    closeMoveSubmenu();
    closeSendSubmenu();
    closeQrSaveSubmenu();
    contextMenu.value = payload;
    void refreshSendTargets();
    void scanContextQr(payload.item);
  }

  function openClipContextMenu(payload: { item: ClipViewItem; index: number; x: number; y: number }) {
    store.setSelectedIndex(payload.index);
    pendingDeleteContextKey.value = null;
    deleteConfirm.cancel();
    closeMoveSubmenu();
    closeSendSubmenu();
    closeQrSaveSubmenu();
    contextMenu.value = payload;
    // 预热「发送到」目标列表与图片二维码检测：不阻塞菜单弹出。
    void refreshSendTargets();
    void scanContextQr(payload.item);
  }

  async function pasteContextItem() {
    const item = contextMenu.value?.item;
    fullClose();
    if (!item) return;
    await store.applyItem(item);
  }

  async function copyContextItem() {
    const item = contextMenu.value?.item;
    fullClose();
    if (!item) return;
    await store.copyItem(item);
  }

  async function renameContextItem() {
    const item = contextMenu.value?.item;
    fullClose();
    if (!item) return;

    await options.onStartRename(item);
  }

  async function addContextItemToCategory(categoryId: string) {
    const item = contextMenu.value?.item;
    if (!item) return;
    fullClose();
    await addItemToCategory(item, categoryId);
  }

  async function addItemToCategory(item: ClipViewItem, categoryId: string) {
    const clipId = originalClipId(item);
    await store.addToCategory(clipId, categoryId);
  }

  async function deleteContextItem() {
    const item = contextMenu.value?.item;
    if (!item) return;

    const deleteKey = contextItemKey(item);
    if (pendingDeleteContextKey.value !== deleteKey) {
      pendingDeleteContextKey.value = deleteKey;
      return;
    }

    fullClose();
    if (item.collection === "history") {
      await store.deleteClip(item.id);
      return;
    }

    await store.removeCategoryItem(item.id);
  }

  async function deleteSelectedItem(item: ClipViewItem) {
    deleteConfirm.cancel();
    if (item.collection === "history") {
      await store.deleteClip(item.id);
      return;
    }

    await store.removeCategoryItem(item.id);
  }

  function contextDeleteLabel(item: ClipViewItem) {
    const isPending = pendingDeleteContextKey.value === contextItemKey(item);
    if (item.collection === "history") return isPending ? t("common.confirmDelete") : t("common.delete");
    return isPending ? t("context.confirmRemove") : t("context.removeFromCategory");
  }

  async function createCategoryForContextItem() {
    const item = contextMenu.value?.item;
    if (!item) return;

    fullClose();
    const clipId = originalClipId(item);
    const color = CATEGORY_COLORS[category.categories.length % CATEGORY_COLORS.length];
    const { category: created, item: categoryItem } = await ipasteApi.createCategoryWithClip(t("category.newCategory"), color, clipId);
    category.categories.push(created);
    category.categoryItems.push(categoryItem);
    store.clips = store.clips.map((clip) =>
      clip.id === clipId ? { ...clip, favoriteCount: clip.favoriteCount + 1 } : clip,
    );
    store.selectCategory(created.id);
    sync.syncCloudInBackground();
    editingCategoryId.value = created.id;
  }

  function openMoveSubmenu() {
    clearMoveSubmenuCloseTimer();
    // 子菜单互斥：展开移动子菜单时立即收起其余子菜单，避免层叠。
    closeSendSubmenu();
    closeQrSaveSubmenu();
    showMoveSubmenu.value = true;
  }

  function scheduleCloseMoveSubmenu() {
    clearMoveSubmenuCloseTimer();
    moveSubmenuCloseTimer = window.setTimeout(() => {
      showMoveSubmenu.value = false;
      moveSubmenuCloseTimer = null;
    }, 120);
  }

  function closeMoveSubmenu() {
    clearMoveSubmenuCloseTimer();
    showMoveSubmenu.value = false;
  }

  function clearMoveSubmenuCloseTimer() {
    if (moveSubmenuCloseTimer === null) return;
    window.clearTimeout(moveSubmenuCloseTimer);
    moveSubmenuCloseTimer = null;
  }

  function openSendSubmenu() {
    clearSendSubmenuCloseTimer();
    closeMoveSubmenu();
    closeQrSaveSubmenu();
    showSendSubmenu.value = true;
    // 展开即刷新：设备在线态可能自右键预热后又变化。
    void refreshSendTargets();
  }

  function scheduleCloseSendSubmenu() {
    clearSendSubmenuCloseTimer();
    sendSubmenuCloseTimer = window.setTimeout(() => {
      showSendSubmenu.value = false;
      sendSubmenuCloseTimer = null;
    }, 120);
  }

  function closeSendSubmenu() {
    clearSendSubmenuCloseTimer();
    showSendSubmenu.value = false;
  }

  function clearSendSubmenuCloseTimer() {
    if (sendSubmenuCloseTimer === null) return;
    window.clearTimeout(sendSubmenuCloseTimer);
    sendSubmenuCloseTimer = null;
  }

  function openQrSaveSubmenu() {
    clearQrSaveSubmenuCloseTimer();
    closeMoveSubmenu();
    closeSendSubmenu();
    showQrSaveSubmenu.value = true;
  }

  function scheduleCloseQrSaveSubmenu() {
    clearQrSaveSubmenuCloseTimer();
    qrSaveSubmenuCloseTimer = window.setTimeout(() => {
      showQrSaveSubmenu.value = false;
      qrSaveSubmenuCloseTimer = null;
    }, 120);
  }

  function closeQrSaveSubmenu() {
    clearQrSaveSubmenuCloseTimer();
    showQrSaveSubmenu.value = false;
  }

  function clearQrSaveSubmenuCloseTimer() {
    if (qrSaveSubmenuCloseTimer === null) return;
    window.clearTimeout(qrSaveSubmenuCloseTimer);
    qrSaveSubmenuCloseTimer = null;
  }

  async function copyContextQrCode(code: QrCodeItem) {
    fullClose();
    try {
      const clipType = code.kind === "url" ? "link" : "text";
      await ipasteApi.copyClip(clipType, code.rawText);
      ui.pushToast(t("qr.copiedToast"));
    } catch (unknownError) {
      showError(unknownError);
    }
  }

  async function copyContextQrWifiPassword(code: QrCodeItem) {
    const password = code.wifiInfo?.password;
    fullClose();
    if (!password) return;
    try {
      await ipasteApi.copyClip("text", password);
      ui.pushToast(t("qr.copiedToast"));
    } catch (unknownError) {
      showError(unknownError);
    }
  }

  function requestOpenContextQrUrl(code: QrCodeItem) {
    fullClose();
    if (!isOpenableQrCode(code)) return;
    pendingOpenQrCode.value = code;
  }

  function cancelOpenContextQrUrl() {
    pendingOpenQrCode.value = null;
  }

  async function confirmOpenContextQrUrl() {
    const target = pendingOpenQrCode.value;
    pendingOpenQrCode.value = null;
    if (!target?.urlInfo) return;
    try {
      await ipasteApi.openQrUrl(target.urlInfo.normalizedUrl);
    } catch (unknownError) {
      showError(unknownError);
    }
  }

  async function saveContextQrToCategory(categoryId: string, code: QrCodeItem) {
    fullClose();
    try {
      const displayName = buildQrCategoryDisplayName(code);
      await category.addTextToCategory(categoryId, code.rawText, displayName);
      const categoryName = category.categories.find((entry) => entry.id === categoryId)?.name ?? "";
      ui.pushToast(t("qr.savedToCategoryToast", { name: categoryName }));
    } catch (unknownError) {
      showError(unknownError);
    }
  }

  async function createCategoryForContextQr(code: QrCodeItem) {
    fullClose();
    try {
      const displayName = buildQrCategoryDisplayName(code);
      const { category: created } = await category.createCategoryWithText(
        t("category.newCategory"),
        code.rawText,
        displayName,
      );
      store.selectCategory(created.id);
      editingCategoryId.value = created.id;
      ui.pushToast(t("qr.savedToCategoryToast", { name: created.name }));
    } catch (unknownError) {
      showError(unknownError);
    }
  }

  async function viewAllContextQrCodes() {
    const item = contextMenu.value?.item;
    fullClose();
    if (!item) return;
    await options.onOpenViewer?.(item);
  }

  /** 发送当前右键条目到目标设备（`__all__` 哨兵 → target=null 广播全部在线）。 */
  async function sendClipTo(targetId: string) {
    const item = contextMenu.value?.item;
    fullClose();
    if (!item) return;
    try {
      await ipasteApi.deviceSendClip(
        targetId === SEND_TARGET_ALL ? null : targetId,
        clipSourceOf(item),
      );
    } catch (unknownError) {
      showError(unknownError);
    }
  }

  /** history 条目走 clips 表 id；分组条目走 category_items.id + 所属分组（后端附带分组名/颜色）。 */
  function clipSourceOf(item: ClipViewItem): LanClipSource {
    return item.collection === "history"
      ? { kind: "item", id: item.id }
      : { kind: "categoryItem", id: item.id, categoryId: item.categoryId };
  }

  function resetPendingDelete() {
    pendingDeleteContextKey.value = null;
  }

  function close() {
    qrScanSeq += 1;
    contextMenu.value = null;
    contextQrCodes.value = [];
    isScanningContextQr.value = false;
    pendingDeleteContextKey.value = null;
    deleteConfirm.cancel();
    closeMoveSubmenu();
    closeSendSubmenu();
    closeQrSaveSubmenu();
  }

  function fullClose() {
    if (options.onFullClose) {
      options.onFullClose();
      return;
    }
    close();
  }

  return {
    contextMenu,
    showMoveSubmenu,
    showSendSubmenu,
    showQrSaveSubmenu,
    contextQrCodes,
    isScanningContextQr,
    pendingOpenQrCode,
    sendTargetList,
    pendingDeleteContextKey,
    pendingDeleteByKey,
    editingCategoryId,
    contextDeleteLabel,
    openFallbackContextMenu,
    openClipContextMenu,
    pasteContextItem,
    copyContextItem,
    renameContextItem,
    addContextItemToCategory,
    deleteContextItem,
    deleteSelectedItem,
    createCategoryForContextItem,
    sendClipTo,
    copyContextQrCode,
    copyContextQrWifiPassword,
    requestOpenContextQrUrl,
    cancelOpenContextQrUrl,
    confirmOpenContextQrUrl,
    saveContextQrToCategory,
    createCategoryForContextQr,
    viewAllContextQrCodes,
    openMoveSubmenu,
    scheduleCloseMoveSubmenu,
    closeMoveSubmenu,
    clearMoveSubmenuCloseTimer,
    openSendSubmenu,
    scheduleCloseSendSubmenu,
    closeSendSubmenu,
    clearSendSubmenuCloseTimer,
    openQrSaveSubmenu,
    scheduleCloseQrSaveSubmenu,
    closeQrSaveSubmenu,
    clearQrSaveSubmenuCloseTimer,
    resetPendingDelete,
    close,
  };
}
