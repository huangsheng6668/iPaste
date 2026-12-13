<script setup lang="ts">
import { subscribe, type UnlistenFn } from "./platform/events";
import { computed, defineAsyncComponent, nextTick, onMounted, onUnmounted, ref, watch } from "vue";
import { AlertCircle } from "lucide-vue-next";
import ClipContextMenu from "./components/ClipContextMenu.vue";
import QrOpenConfirmModal from "./components/qr/QrOpenConfirmModal.vue";
import AutomationContextMenu from "./components/AutomationContextMenu.vue";
import AutomationDetailDialog from "./components/AutomationDetailDialog.vue";
import AutomationEditorDialog from "./components/AutomationEditorDialog.vue";
import AutomationImportPreviewDialog from "./components/AutomationImportPreviewDialog.vue";
// 辅助窗口按 kind 懒加载：5 类窗口共用同一份 App.vue 入口，静态导入会让每个
// 窗口（含全局快捷键即时拉起的 OCR 遮罩/结果窗）都先下载全量组件代码再渲染
// 一个分支。拆成异步 chunk 后各窗口只拉取自己需要的部分，遮罩窗可见更快。
const ClipViewerWindow = defineAsyncComponent(() => import("./components/ClipViewerWindow.vue"));
const OcrOverlayWindow = defineAsyncComponent(() => import("./components/OcrOverlayWindow.vue"));
const OcrResultWindow = defineAsyncComponent(() => import("./components/OcrResultWindow.vue"));
const LanSyncPanel = defineAsyncComponent(() => import("./components/LanSyncPanel.vue"));
const SettingsWindow = defineAsyncComponent(() => import("./components/SettingsWindow.vue"));
import ErrorToast from "./components/ErrorToast.vue";
import CommandSearchBar from "./components/CommandSearchBar.vue";
import CategoryRail from "./components/CategoryRail.vue";
import TypeFilterBar from "./components/TypeFilterBar.vue";
import ClipListPane from "./components/ClipListPane.vue";
import ClipInspectorPane from "./components/ClipInspectorPane.vue";
import KeyboardActionBar from "./components/KeyboardActionBar.vue";
import UpdateDialog from "./components/UpdateDialog.vue";
import { useUpdater } from "./composables/useUpdater";
import { useAppEvents } from "./composables/useAppEvents";
import { useAutomationFlow } from "./composables/useAutomationFlow";
import { useClipContextMenu } from "./composables/useClipContextMenu";
import { useClipListScroll } from "./composables/useClipListScroll";
import { useDragSort } from "./composables/useDragSort";
import { useInlineRename } from "./composables/useInlineRename";
import { usePanelKeyboard } from "./composables/usePanelKeyboard";
import type { PanelCommand, PanelContext } from "./composables/panelKeymap";
import { useWindowRoute } from "./composables/useWindowRoute";
import { usePanelDomLifecycle } from "./composables/usePanelDomLifecycle";
import { useQuickPreview } from "./composables/useQuickPreview";
import { t } from "./i18n";
import { contextItemKey, originalClipId } from "./lib/clipKeys";
import { categoryViewItem } from "./lib/clipViewItems";
import { isMacOs, isTauri } from "./lib/env";
import { categoryDisplayName, formatShortcut } from "./lib/format";
import { ipasteApi } from "./lib/ipasteApi";
import { useIpasteStore } from "./stores/ipasteStore";
import { useSettingsStore } from "./stores/settingsStore";
import { useCategoryStore } from "./stores/categoryStore";
import { useAutomationStore } from "./stores/automationStore";
import { useCloudSyncStore } from "./stores/cloudSyncStore";
import { showError, useUiStore } from "./stores/uiStore";
import { SEND_TARGET_ALL } from "./lib/deviceDisplay";
import { IPASTE_EVENTS } from "./types/generated/events";
import type { AutomationAction, Category, CategoryItem, ClipViewItem } from "./types";

const store = useIpasteStore();
const settingsStore = useSettingsStore();
const categoryStore = useCategoryStore();
const automationStore = useAutomationStore();
const cloudSyncStore = useCloudSyncStore();
const updater = useUpdater();
// 窗口类型的唯一来源（useWindowRoute）：模板与脚本都读同一个值。
const { windowKind, isMainWindow } = useWindowRoute();
const isPreservingCurrentApp = ref(false);
// 面板入场动画由原生可见性事件驱动：Tauri 显示窗口可能晚于组件挂载，
// 若挂在挂载/入场类上会播在不可见时。隐藏时复位，再次唤出可重放。
const panelEntering = ref(false);
let panelVisible = false;
let panelEnterTimer: ReturnType<typeof setTimeout> | null = null;
let unlistenShortcutOpened: UnlistenFn | null = null;
let unlistenPanelVisibilityChanged: UnlistenFn | null = null;
let lastUpdateCheckAt = 0;
let suppressNextItemSelect = false;

// 行内重命名：选中同步与落库路径（store.renameClip）由 App 注入。
const inlineRename = useInlineRename({
  onBegin: (item) => {
    const index = store.visibleItems.findIndex((visibleItem) => contextItemKey(visibleItem) === contextItemKey(item));
    if (index >= 0) {
      store.setSelectedIndex(index);
    }
  },
  onCommit: (item, name) => store.renameClip(item, name),
});
const {
  renamingKey: editingClipKey,
  renameValue: editingClipName,
  begin: startEditingClipName,
  commit: commitEditingClipName,
  cancel: cancelEditingClipName,
} = inlineRename;

const clipMenu = useClipContextMenu(store, {
  onStartRename: startEditingClipName,
  onOpenViewer: (item) => openClipViewer(item),
  onFullClose: closeFloatingLayers,
});
const {
  contextMenu,
  editingCategoryId,
  showMoveSubmenu,
  showSendSubmenu,
  showQrSaveSubmenu,
  contextQrCodes,
  pendingOpenQrCode,
  sendTargetList,
  pendingDeleteContextKey,
  pendingDeleteByKey,
  contextDeleteLabel,
  openClipContextMenu,
  pasteContextItem,
  copyContextItem,
  renameContextItem,
  addContextItemToCategory,
  deleteContextItem,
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
} = clipMenu;

const quickPreview = useQuickPreview({
  visibleItems: () => store.visibleItems,
  isMenuOpen: () => Boolean(contextMenu.value),
  isEditing: () => editingClipKey.value !== null,
  isMacOs,
});
const {
  hoverPreviewItem,
  clearHoveredPreviewItem,
  handleSelectionChange,
  clearQuickPreviewTimer,
} = quickPreview;

const automationFlow = useAutomationFlow(store, hidePanelFromUi);
const {
  automationEditorOpen,
  automationEditorAction,
  automationContextMenu,
  automationDetailOpen,
  automationDetailAction,
  importPreviewOpen,
  importPreviewItems,
  confirmImportAutomations,
  cancelImportAutomations,
  importFileInput,
  selectActionCard,
  runSelectedAction,
  openAutomationEditor,
  saveAutomation,
  deleteAutomationAction,
  copyAutomationCommand,
  openAutomationContextMenu,
  closeAutomationContextMenu,
  openAutomationDetail,
  exportAllAutomations,
  triggerImport,
  onImportFileSelected,
  watchClosePanelRequest,
} = automationFlow;

const panelKeyboard = usePanelKeyboard({
  // store 派生的面板态：键位表据此决定落点（automation 页签 vs 条目列表）。
  context: () => ({
    isAutomationMode: store.selectedCategoryId === "automation",
    hasSearchQuery: store.search.trim() !== "",
  }),
  dispatch: dispatchPanelCommand,
  quickPreview,
  clipMenu,
  closeFloatingLayers,
  isModalOpen: () =>
    automationEditorOpen.value ||
    importPreviewOpen.value ||
    automationDetailOpen.value ||
    updater.updateDialogOpen.value ||
    Boolean(pendingOpenQrCode.value),
  isEditingName: () => editingClipKey.value !== null || editingCategoryId.value !== null,
});
const { handleKeydown, handleKeyup } = panelKeyboard;

// 主面板的全局监听（keyup/keydown 捕获、选区变化、窗口失焦、可见性）；
// 辅助窗口 enabled=false，既不注册也不注销。
usePanelDomLifecycle(
  {
    onKeydown: handleKeydown,
    onKeyup: handleKeyup,
    onSelectionChange: handleSelectionChange,
    onWindowBlur: closeFloatingLayers,
    onVisibilityChange: handleVisibilityChange,
  },
  { enabled: isMainWindow },
);

const {
  clipListElement,
  handleClipListScroll,
  showClipListScrollbar,
  resetClipListScroll,
  setupWatches,
  cleanup: cleanupClipListScroll,
} = useClipListScroll({ store });

// ClipListPane 的根节点才是滚动容器，函数 ref 经 prop 转发拿到它。
function setClipListElement(el: unknown) {
  clipListElement.value = el instanceof HTMLElement ? el : null;
}

const itemDrag = useDragSort<ClipViewItem>({
  canStart: ({ item, event }) =>
    canReorderVisibleItems.value && item.collection === "category" && event.button === 0,
  items: () => store.visibleItems.filter((item) => item.collection === "category"),
  itemKey: contextItemKey,
  itemId: (item) => item.id,
  targetFromPoint: itemTargetFromPoint,
  onReorder: (orderedIds) => store.reorderCategoryItems(store.selectedCategoryId, orderedIds),
  container: () => clipListElement.value,
  orientation: "vertical",
  isActive: () => canReorderVisibleItems.value,
  onDragStarted: () => {
    pendingDeleteContextKey.value = null;
    closeMoveSubmenu();
    closeSendSubmenu();
    closeQrSaveSubmenu();
  },
  onDragFinished: () => {
    suppressNextItemSelect = true;
    window.setTimeout(() => {
      suppressNextItemSelect = false;
    }, 0);
  },
  onEdgeScroll: () => showClipListScrollbar(),
});
const {
  draggingKey: draggingItemKey,
  dropTargetKey: itemDropTargetKey,
  dropSide: itemDropSide,
  dragStyle: itemDragStyle,
  cleanup: cleanupItemDrag,
} = itemDrag;

// 三个分类聚合表合并为一次遍历：此前 categoryById / categoriesByHash /
// categoryItemCounts 各遍历全部 categoryItems，且 categoriesByHash 用
// spread 建组（同一 hash 有 k 个分类时 O(k²)）。每次快照 hydrate 替换
// categoryItems 都会三个一起重算。
const categoryAggregates = computed(() => {
  const byId: Record<string, Category> = {};
  const byHash: Record<string, Category[]> = {};
  const itemCounts: Record<string, number> = {};
  for (const category of categoryStore.categories) {
    byId[category.id] = category;
  }
  for (const item of categoryStore.categoryItems) {
    const category = byId[item.categoryId];
    if (category) {
      const group = byHash[item.contentHash];
      if (group) group.push(category);
      else byHash[item.contentHash] = [category];
    }
    itemCounts[item.categoryId] = (itemCounts[item.categoryId] ?? 0) + 1;
  }
  return { byId, byHash, itemCounts };
});

const categoryById = computed(() => categoryAggregates.value.byId);
const categoriesByHash = computed(() => categoryAggregates.value.byHash);
const categoryItemCounts = computed(() => categoryAggregates.value.itemCounts);

const formattedShortcut = computed(() => `${formatShortcut("CommandOrControl+F")} ${t("shortcut.search")}`);
const canReorderVisibleItems = computed(() =>
  store.selectedCategoryId !== "history" && !store.search.trim() && store.visibleItems.length > 1,
);

onMounted(async () => {
  if (!isMainWindow) return;

  setupWatches();

  await store.load();
  await automationStore.loadAutomations();
  watchClosePanelRequest();
  await useAppEvents(store);
  if (isTauri) {
    scheduleSilentUpdateCheck();
  }
  if (isTauri) {
    unlistenShortcutOpened = await subscribe(IPASTE_EVENTS.shortcutOpened, closeFloatingLayers);
    unlistenPanelVisibilityChanged = await subscribe<{ visible: boolean; preservesCurrentApp: boolean; nativePanel?: boolean }>(
      IPASTE_EVENTS.panelVisibilityChanged,
      (payload) => {
        applyPanelVisibility(payload);
      },
    );
  }
});

onUnmounted(() => {
  if (!isMainWindow) return;

  clearMoveSubmenuCloseTimer();
  clearSendSubmenuCloseTimer();
  clearQrSaveSubmenuCloseTimer();
  if (panelEnterTimer) {
    clearTimeout(panelEnterTimer);
    panelEnterTimer = null;
  }
  cleanupClipListScroll();
  clearQuickPreviewTimer();
  cleanupItemDrag();
  unlistenShortcutOpened?.();
  unlistenPanelVisibilityChanged?.();
  unlistenShortcutOpened = null;
  unlistenPanelVisibilityChanged = null;
  document.body.classList.remove("ipaste-preserve-current-app");
  // 停掉挂起的后台云同步计时器（主窗口卸载即应用退出的场景下与进程消亡等价）。
  cloudSyncStore.dispose();
});

watch(isPreservingCurrentApp, (preservesCurrentApp) => {
  document.body.classList.toggle("ipaste-preserve-current-app", preservesCurrentApp);
});

function applyPanelVisibility(
  payload: { visible: boolean; preservesCurrentApp: boolean; nativePanel?: boolean },
  activateDefault = false,
) {
  closeFloatingLayers();
  const nativePanel = payload.visible && Boolean(payload.nativePanel);
  isPreservingCurrentApp.value = payload.visible && payload.preservesCurrentApp && !nativePanel;
  if (!payload.visible) {
    panelVisible = false;
    panelEntering.value = false;
    cancelOpenContextQrUrl();
    store.clearSearch();
    store.resetTypeFilter();
    resetClipListScroll();
    blurActiveElement();
    return;
  }

  if (!panelVisible) {
    panelVisible = true;
    panelEntering.value = true;
    if (panelEnterTimer) clearTimeout(panelEnterTimer);
    panelEnterTimer = setTimeout(() => {
      panelEntering.value = false;
      panelEnterTimer = null;
    }, 180);
  }

  if (activateDefault) {
    store.activatePanelDefault();
  }
  if (!nativePanel) {
    scheduleActiveElementBlur();
  }
  blurCategoryFocus();
  scheduleSilentUpdateCheck();
}

async function createCategory() {
  const category = await store.createCategory(t("category.newCategory"));
  editingCategoryId.value = category.id;
}

async function renameCategory(category: Category, name: string) {
  if (!name || name === category.name) return;
  await store.renameCategory(category, name);
}

async function updateCategoryColor(category: Category, color: string) {
  await store.updateCategoryColor(category, color);
}

async function editCategory(id: string) {
  editingCategoryId.value = id;
}

function finishEditingCategory() {
  editingCategoryId.value = null;
}

async function deleteCategory(id: string) {
  await store.deleteCategory(id);
}

/** 分类栏拖拽排序落点（分类栏此前长期未被挂载，这个 handler 是补回的一环）。 */
async function reorderCategories(categoryIds: string[]) {
  await store.reorderCategories(categoryIds);
}

/**
 * 整组发送分类：v4 的「发送整个分组」入口在 v5 把分类移到主面板后丢失，
 * 这里补回。`__all__` 哨兵 → target=null 广播全部在线设备。
 */
async function sendCategoryTo(categoryId: string, targetId: string) {
  try {
    const result = await ipasteApi.deviceSendCategory(
      targetId === SEND_TARGET_ALL ? null : targetId,
      categoryId,
    );
    const ui = useUiStore();
    if (result.failed > 0) {
      ui.pushToast(t("category.sendPartial", { sent: result.sent, failed: result.failed }));
      return;
    }
    ui.pushToast(t("category.sent", { name: result.categoryName, sent: result.sent }));
  } catch (unknownError) {
    showError(unknownError);
  }
}

// 空分类标签数组共享同一冻结实例：itemCategoryTags 在每帧渲染中对每个
// 列表项调用，避免为无分类条目（绝大多数）反复分配新数组让子组件误判
// props 变化。单分类的 [category] 数组同样按分类对象缓存。
const EMPTY_CATEGORY_TAGS: Category[] = [];
Object.freeze(EMPTY_CATEGORY_TAGS);
const singleTagCache = new WeakMap<Category, Category[]>();

function itemCategoryTags(item: ClipViewItem) {
  if (item.collection === "history") return categoriesByHash.value[item.contentHash] ?? EMPTY_CATEGORY_TAGS;

  const categoryId = "categoryId" in item ? item.categoryId : store.selectedCategoryId;
  const category = categoryById.value[categoryId];
  if (!category) return EMPTY_CATEGORY_TAGS;
  let tags = singleTagCache.get(category);
  if (!tags) {
    tags = [category];
    singleTagCache.set(category, tags);
  }
  return tags;
}

/** 分类条目 → 视图条目：走 WeakMap 稳定包装（lib/clipViewItems），同一条目返回同一引用。 */
function toCategoryClipViewItem(item: CategoryItem): ClipViewItem {
  return categoryViewItem(item);
}

function startItemDrag(payload: { item: ClipViewItem; index: number; event: PointerEvent }) {
  payload.event.preventDefault();
  itemDrag.start(payload);
}

function itemTargetFromPoint(clientX: number, clientY: number) {
  const element = document.elementFromPoint(clientX, clientY);
  const card = element instanceof Element ? element.closest<HTMLElement>("[data-item-key]") : null;
  if (!card || !clipListElement.value?.contains(card)) return null;

  const key = card.dataset.itemKey;
  const id = card.dataset.itemId;
  if (!key || !id) return null;
  return {
    key,
    id,
    rect: card.getBoundingClientRect(),
  };
}

function selectClipCard(index: number) {
  if (suppressNextItemSelect) {
    suppressNextItemSelect = false;
    return;
  }

  pendingDeleteByKey.value = null;
  store.setSelectedIndex(index);
}

/** 移动 automation 选择：与原实现的上下界钳制一致。 */
function moveAutomationSelection(delta: number) {
  automationStore.selectedActionIndex = delta > 0
    ? Math.min(automationStore.selectedActionIndex + delta, Math.max(automationStore.visibleActions.length - 1, 0))
    : Math.max(automationStore.selectedActionIndex + delta, 0);
}

function focusSearchInput() {
  const input = document.querySelector<HTMLInputElement>(".raycast-search-input");
  input?.focus();
  input?.select();
}

/**
 * 面板键盘命令落点（Task 21 从 usePanelKeyboard 的分支体原样搬来）。
 * 键位判定在 panelKeymap，这里只负责"按当前页签执行哪段副作用"。
 */
function dispatchPanelCommand(command: PanelCommand, ctx: PanelContext) {
  const selectedAction = () => automationStore.visibleActions[automationStore.selectedActionIndex];

  switch (command.type) {
    case "move":
      if (ctx.isAutomationMode) {
        moveAutomationSelection(command.delta);
      } else {
        store.moveSelection(command.delta);
      }
      return;

    case "activate":
      if (ctx.isAutomationMode) {
        const action = selectedAction();
        if (action) runSelectedAction(action);
      } else {
        void store.applySelected();
      }
      return;

    case "copy":
      if (ctx.isAutomationMode) {
        const action = selectedAction();
        if (action) void copyAutomationCommand(action);
      } else {
        const item = store.visibleItems[store.selectedIndex];
        if (item) void store.copyItem(item);
      }
      return;

    case "delete":
      if (ctx.isAutomationMode) {
        const action = selectedAction();
        if (action) void deleteAutomationAction(action);
      } else {
        const item = store.visibleItems[store.selectedIndex];
        if (!item) return;

        const key = contextItemKey(item);
        // 键盘两击确认统一走 deleteConfirm；pendingDeleteContextKey 只属于右键菜单。
        if (pendingDeleteByKey.value === key) {
          void clipMenu.deleteSelectedItem(item);
        } else {
          pendingDeleteByKey.value = key;
        }
      }
      return;

    case "openViewer": {
      const item = store.visibleItems[store.selectedIndex];
      if (item) void openClipViewer(item);
      return;
    }

    case "editAction": {
      const action = selectedAction();
      if (action) openAutomationEditor(action);
      return;
    }

    case "toggleCategory":
      closeFloatingLayers();
      finishEditingCategory();
      store.selectCategory(store.selectedCategoryId === "automation" ? "history" : "automation");
      return;

    case "cycleCategory": {
      const categoryIds = store.allCategoryIds;
      const length = categoryIds.length;
      // 只有一个分类时不做任何事（含不关闭浮层），与原实现一致。
      if (length <= 1) return;

      const currentIndex = categoryIds.indexOf(store.selectedCategoryId);
      const nextIndex = currentIndex === -1 ? 0 : (currentIndex + command.delta + length) % length;
      const targetCategoryId = categoryIds[nextIndex];

      closeFloatingLayers();
      finishEditingCategory();
      if (targetCategoryId && targetCategoryId !== store.selectedCategoryId) {
        store.selectCategory(targetCategoryId);
      }
      return;
    }

    case "selectCategoryIndex": {
      const targetCategoryId = store.allCategoryIds[command.index];
      // 下标越界时只消费按键（原实现在此处直接 return true）。
      if (!targetCategoryId) return;

      closeFloatingLayers();
      finishEditingCategory();
      if (targetCategoryId !== store.selectedCategoryId) {
        store.selectCategory(targetCategoryId);
      }
      return;
    }

    case "focusSearch":
      focusSearchInput();
      return;

    case "cycleTypeFilter":
      store.cycleTypeFilter(command.delta);
      return;

    case "escape":
      if (ctx.isSearchTarget && store.search.trim()) {
        store.clearSearch();
        return;
      }
      void hidePanelFromUi();
      return;

    case "none":
      return;
  }
}

async function openClipViewer(item: ClipViewItem, autoRecognize = false) {
  await ipasteApi.openClipViewer(item, originalClipId(item), autoRecognize);
}

async function hidePanelFromUi() {
  blurActiveElement();
  await store.hidePanel();
}

function scheduleActiveElementBlur() {
  void nextTick(() => {
    window.requestAnimationFrame(blurActiveElement);
  });
}

function blurActiveElement() {
  const activeElement = document.activeElement;
  if (activeElement instanceof HTMLElement && activeElement !== document.body) {
    activeElement.blur();
  }
}

function blurCategoryFocus() {
  window.requestAnimationFrame(() => {
    const activeElement = document.activeElement;
    if (activeElement instanceof HTMLElement && activeElement.closest(".tag-strip")) {
      activeElement.blur();
    }
  });
}

function closeFloatingLayers() {
  clipMenu.close();
  quickPreview.resetQuickPreviewState();
}

// 输入框保留原生右键（剪切/复制/粘贴），空白区域屏蔽 WebView 默认菜单
function suppressDefaultContextMenu(event: MouseEvent) {
  const target = event.target as HTMLElement | null;
  if (target?.closest("input, textarea, [contenteditable='true']")) return;
  if (event.defaultPrevented) return;
  event.preventDefault();
}

function handleVisibilityChange() {
  if (document.hidden) {
    closeFloatingLayers();
  } else {
    scheduleSilentUpdateCheck();
  }
}

function scheduleSilentUpdateCheck() {
  if (!isTauri) return;

  const now = Date.now();
  if (now - lastUpdateCheckAt < 30 * 60 * 1000) return;
  lastUpdateCheckAt = now;
  void updater.checkForUpdate({ silent: true });
}

const selectedClipItem = computed(() => store.visibleItems[store.selectedIndex] ?? null);
const selectedAutomationAction = computed(() => automationStore.visibleActions[automationStore.selectedActionIndex] ?? null);

const nextCategoryLabel = computed(() => {
  const categoryNamesById = new Map<string, string>([
    ["history", t("category.history")],
    ...categoryStore.categories.map((c) => [c.id, categoryDisplayName(c.name)] as const),
    ["automation", t("automation.entry")],
  ]);
  const ids = store.allCategoryIds;
  const currentIndex = ids.indexOf(store.selectedCategoryId);
  const nextId = ids[currentIndex >= 0 ? (currentIndex + 1) % ids.length : 0] ?? "history";
  return categoryNamesById.get(nextId) || t("category.history");
});
</script>

<template>
  <SettingsWindow v-if="windowKind === 'settings'" />
  <ClipViewerWindow v-else-if="windowKind === 'clip-viewer'" />
  <LanSyncPanel v-else-if="windowKind === 'lan-sync'" />
  <OcrOverlayWindow v-else-if="windowKind === 'ocr-overlay'" />
  <OcrResultWindow v-else-if="windowKind === 'ocr-result'" />

  <main
    v-else
    class="raycast-container"
    :class="{ 'app-shell-preserve-current-app': isPreservingCurrentApp, 'panel-entering': panelEntering }"
    @click="closeFloatingLayers"
    @contextmenu="suppressDefaultContextMenu"
  >
    <!-- Top Command Search -->
    <CommandSearchBar
      :search-query="store.search"
      :shortcut="formattedShortcut"
      :append-copy-enabled="store.isAppendCopyEnabled"
      :append-copy-timeout-minutes="settingsStore.appendCopyTimeoutMinutes"
      :has-update="updater.hasAvailableUpdate.value"
      :checking-update="updater.updateStatus.value === 'checking'"
      @update:search-query="store.search = $event"
      @toggle-settings="store.showSettings"
      @toggle-append-copy="store.toggleAppendCopy"
      @open-update="updater.openUpdateDialog"
      @close="hidePanelFromUi"
    />

    <!-- Category Rail：分类的选中/新建/重命名/改色/删除/拖拽排序唯一入口 -->
    <CategoryRail
      :categories="categoryStore.categories"
      :selected-category-id="store.selectedCategoryId"
      :editing-category-id="editingCategoryId"
      :history-count="store.clipTotalCount"
      :category-counts="categoryItemCounts"
      orientation="horizontal"
      @select="store.selectCategory"
      @create="createCategory"
      @edit="editCategory"
      @rename="renameCategory"
      @recolor="updateCategoryColor"
      @finish-editing="finishEditingCategory"
      @delete="deleteCategory"
      @reorder="reorderCategories"
      @send-category="sendCategoryTo"
    />

    <!-- 类型筛选（全部/文本/图片）：仅历史页签——分类是用户手动整理的小集合，不再细分 -->
    <TypeFilterBar
      v-if="store.selectedCategoryId === 'history'"
      :filter="store.typeFilter"
      :total-count="store.clipTextCount + store.clipImageCount"
      :text-count="store.clipTextCount"
      :image-count="store.clipImageCount"
      @select="store.selectTypeFilter"
    />

    <!-- Update Dialog -->
    <UpdateDialog
      :open="updater.updateDialogOpen.value"
      :status="updater.updateStatus.value"
      :update="updater.availableUpdate.value"
      :error="updater.updateError.value"
      :error-phase="updater.updateErrorPhase.value"
      :downloaded-bytes="updater.updateDownloadedBytes.value"
      :total-bytes="updater.updateTotalBytes.value"
      @dismiss="updater.dismissUpdateDialog"
      @install="updater.installAvailableUpdate"
      @relaunch="updater.relaunchForUpdate"
    />

    <!-- Error Banner if any -->
    <div
      v-if="store.error"
      class="error-banner"
      role="alert"
    >
      <AlertCircle class="size-3.5" />
      <span class="min-w-0 flex-1 truncate">{{ store.error }}</span>
    </div>

    <!-- Main Dual-Column Split View -->
    <div class="raycast-main-split">
      <!-- Left Pane: Mini Cards Stream -->
      <ClipListPane
        :list-ref="setClipListElement"
        :items="store.visibleItems"
        :selected-index="store.selectedCategoryId === 'automation' ? automationStore.selectedActionIndex : store.selectedIndex"
        :selected-category-id="store.selectedCategoryId"
        :type-filter="store.typeFilter"
        :has-search-query="store.search.trim() !== ''"
        :is-loading-more="store.isLoadingMoreClips"
        :can-reorder="canReorderVisibleItems"
        :editing-clip-key="editingClipKey"
        :editing-clip-name="editingClipName"
        :pending-delete-key="pendingDeleteByKey"
        :dragging-item-key="draggingItemKey"
        :item-drop-target-key="itemDropTargetKey"
        :item-drop-side="itemDropSide"
        :visible-actions="automationStore.visibleActions"
        :fallback-groups="store.fallbackGroups"
        :item-category-tags="itemCategoryTags"
        :item-drag-style="itemDragStyle"
        :to-category-clip-view-item="toCategoryClipViewItem"
        :qr-summary-by-clip-id="store.qrSummaryByClipId"
        @scroll="handleClipListScroll"
        @select="selectClipCard"
        @apply="store.applyItem"
        @expand="openClipViewer"
        @open-context-menu="openClipContextMenu"
        @update-editing-name="editingClipName = $event"
        @commit-rename="commitEditingClipName"
        @cancel-rename="cancelEditingClipName"
        @reorder-pointer-down="startItemDrag"
        @hover-preview="hoverPreviewItem"
        @leave-preview="clearHoveredPreviewItem"
        @select-action="(action) => selectActionCard(automationStore.visibleActions.findIndex((a: AutomationAction) => a.id === action.id))"
        @run-action="runSelectedAction"
        @edit-action="openAutomationEditor"
        @delete-action="deleteAutomationAction"
        @copy-action="copyAutomationCommand"
        @open-action-context-menu="openAutomationContextMenu($event.action, { clientX: $event.x, clientY: $event.y } as MouseEvent)"
        @create-action="openAutomationEditor(null)"
      />

      <!-- Right Pane: Real-Time Inspector Preview -->
      <ClipInspectorPane
        :item="selectedClipItem"
        :automation-action="selectedAutomationAction"
        :mode="store.selectedCategoryId === 'automation' ? 'actions' : 'clip'"
        @copy="store.copyItem"
        @apply="store.applyItem"
        @expand="openClipViewer"
        @ocr="(item) => openClipViewer(item, true)"
        @run-automation="runSelectedAction"
      />
    </div>

    <!-- Bottom Keyboard Action Bar -->
    <KeyboardActionBar
      :mode="store.selectedCategoryId === 'automation' ? 'automation' : 'history'"
      :is-mac="isMacOs"
      :next-category-name="nextCategoryLabel"
    />

    <!-- Overlays & Dialogs -->
    <ErrorToast />

    <ClipContextMenu
      v-if="contextMenu"
      :context-menu="contextMenu"
      :categories="categoryStore.categories"
      :delete-label="contextDeleteLabel(contextMenu.item)"
      :delete-confirming="pendingDeleteContextKey === contextItemKey(contextMenu.item)"
      :show-move-submenu="showMoveSubmenu"
      :send-targets="sendTargetList"
      :show-send-submenu="showSendSubmenu"
      :qr-codes="contextQrCodes"
      :show-qr-save-submenu="showQrSaveSubmenu"
      @paste="pasteContextItem"
      @copy="copyContextItem"
      @rename="renameContextItem"
      @move-to="addContextItemToCategory"
      @create-category="createCategoryForContextItem"
      @delete="deleteContextItem"
      @open-move-submenu="openMoveSubmenu"
      @schedule-close-move-submenu="scheduleCloseMoveSubmenu"
      @send-clip="sendClipTo"
      @open-send-submenu="openSendSubmenu"
      @schedule-close-send-submenu="scheduleCloseSendSubmenu"
      @copy-qr="copyContextQrCode"
      @copy-qr-password="copyContextQrWifiPassword"
      @open-qr-url="requestOpenContextQrUrl"
      @save-qr-to-category="saveContextQrToCategory"
      @create-category-with-qr="createCategoryForContextQr"
      @view-all-qr="viewAllContextQrCodes"
      @open-qr-save-submenu="openQrSaveSubmenu"
      @schedule-close-qr-save-submenu="scheduleCloseQrSaveSubmenu"
      @reset-pending-delete="resetPendingDelete"
    />

    <QrOpenConfirmModal
      :code="pendingOpenQrCode"
      @confirm="confirmOpenContextQrUrl"
      @cancel="cancelOpenContextQrUrl"
    />

    <AutomationEditorDialog
      :open="automationEditorOpen"
      :action="automationEditorAction"
      @save="saveAutomation"
      @cancel="automationEditorOpen = false"
    />

    <AutomationImportPreviewDialog
      :open="importPreviewOpen"
      :items="importPreviewItems"
      @confirm="void confirmImportAutomations()"
      @cancel="cancelImportAutomations"
    />

    <AutomationDetailDialog
      :open="automationDetailOpen"
      :action="automationDetailAction"
      @run="(action) => { runSelectedAction(action); automationDetailOpen = false; }"
      @close="automationDetailOpen = false"
    />

    <AutomationContextMenu
      v-if="automationContextMenu"
      :automation="automationContextMenu.action"
      :x="automationContextMenu.x"
      :y="automationContextMenu.y"
      @run="runSelectedAction(automationContextMenu.action)"
      @edit="openAutomationEditor(automationContextMenu.action)"
      @copy="copyAutomationCommand(automationContextMenu.action)"
      @detail="openAutomationDetail(automationContextMenu.action)"
      @delete="deleteAutomationAction(automationContextMenu.action)"
      @import="triggerImport"
      @export="exportAllAutomations"
      @close="closeAutomationContextMenu"
    />

    <input
      ref="importFileInput"
      type="file"
      accept=".json"
      class="hidden"
      @change="onImportFileSelected"
    >
  </main>
</template>
