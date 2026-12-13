import { defineStore } from "pinia";
import { computed, ref, watch } from "vue";
import { ipasteApi } from "../lib/ipasteApi";
import { clipMatchesNormalized, clipMatchesSearch, clipMatchesTypeFilter, normalizeSearchQuery } from "../lib/clipSearch";
import { categoryViewItem, historyViewItem } from "../lib/clipViewItems";
import { errorMessage } from "../lib/appError";
import { contextItemKey, originalClipId } from "../lib/clipKeys";
import { orderCategoryItemsByIds } from "./lib/ordering";
import { buildClipQrSummary } from "./lib/qrDisplay";
import { clampIndex, indexForKey, moveIndex } from "./lib/selection";
import { showError } from "./uiStore";
import { useSettingsStore } from "./settingsStore";
import { useCloudSyncStore } from "./cloudSyncStore";
import { useCategoryStore } from "./categoryStore";
import type {
  AppSnapshot,
  CapturedEvent,
  Category,
  CategoryHitGroup,
  CategoryItem,
  ClipItem,
  ClipPage,
  ClipQrDetected,
  ClipTypeFilter,
  ClipUpdatedEvent,
  ClipViewItem,
  QrCodeItem,
} from "../types";

const CLIP_PAGE_SIZE = 20;
/** 类型筛选的循环顺序（键盘 Ctrl/Cmd+G 与 selectTypeFilter 共用）。 */
const TYPE_FILTER_CYCLE: ClipTypeFilter[] = ["all", "text", "image"];

// 视图包装缓存（WeakMap 按源对象键控）：同一 clip/categoryItem 对象在多次
// visibleItems 重算间映射到同一包装对象。列表项 props 身份稳定后，Vue 的
// shouldUpdateComponent 浅比较命中，ClipCard 等子组件跳过无谓重渲。
// 安全前提：本 store 的条目更新全部走不可变替换（map/filter 产出新对象），
// 源对象一旦被替换，包装随之失效并被 GC——不存在原地变异导致缓存过期的问题。
const historyViewCache = new WeakMap<ClipItem, ClipItem & { collection: "history" }>();
const categoryViewCache = new WeakMap<CategoryItem, CategoryItem & { collection: "category" }>();

/** 历史条目 → 面板视图项（同源对象复用同一包装身份）。 */
export function toHistoryViewItem(clip: ClipItem): ClipViewItem {
  let view = historyViewCache.get(clip);
  if (!view) {
    view = { ...clip, collection: "history" };
    historyViewCache.set(clip, view);
  }
  return view;
}

/** 分类条目 → 面板视图项（同源对象复用同一包装身份）。 */
export function toCategoryViewItem(item: CategoryItem): ClipViewItem {
  let view = categoryViewCache.get(item);
  if (!view) {
    view = { ...item, collection: "category" };
    categoryViewCache.set(item, view);
  }
  return view;
}

export const useIpasteStore = defineStore("ipaste", () => {
  const settings = useSettingsStore();
  // 保留天变更后的全量重载回调（原 updateRetentionDays 直接 await load()，行为保持）。
  settings.registerRetentionReloader(() => load());

  const sync = useCloudSyncStore();
  // 云端快照落地（hydrate + clampSelection）留在本 store，经注册注入同步执行器。
  sync.registerSnapshotApplier(() => applyCloudSnapshot());

  const category = useCategoryStore();

  const clips = ref<ClipItem[]>([]);
  const selectedCategoryId = ref<string>("history");
  const selectedIndex = ref(0);
  const search = ref("");
  const closePanelRequested = ref(false);
  const isListening = ref(true);
  const isAppendCopyEnabled = ref(false);
  const isLoading = ref(false);
  const isLoadingMoreClips = ref(false);
  const hasMoreClips = ref(false);
  const fallbackGroups = ref<CategoryHitGroup[]>([]);
  const clipTotalCount = ref(0);
  const visibleHistoryTotalCount = ref(0);
  /** 历史类型筛选（全部/文本/图片）；实际过滤在 SQL 层，这里只保存视图状态与徽章计数。 */
  const typeFilter = ref<ClipTypeFilter>("all");
  const clipTextCount = ref(0);
  const clipImageCount = ref(0);
  /** 仅驻留内存的剪贴图片二维码摘要（由后台扫描事件与右键按需检测填充，不落库/不同步）。 */
  const qrSummaryByClipId = ref<Record<string, ClipQrDetected>>({});
  const error = ref<string | null>(null);
  let clipRequestId = 0;
  let searchDebounceTimer: ReturnType<typeof setTimeout> | null = null;
  /** load() 的 in-flight 句柄：并发快照请求复用同一次 IPC（见 load）。 */
  let loadInFlight: Promise<void> | null = null;

  // 本地过滤用的防抖搜索词：每按键同步跑全量本地过滤，在长历史/大文本下是
  // O(已加载条数 × 全文长度) 的 toLowerCase 分配，连续按键会掉帧。120ms
  // 合并窗口短于后端搜索重载防抖（useClipListScroll.scheduleSearchReload
  // 的 160ms），本地 narrowing 先落地、后端权威结果随后替换。
  const debouncedSearch = ref("");

  watch(search, (value) => {
    if (searchDebounceTimer !== null) {
      clearTimeout(searchDebounceTimer);
      searchDebounceTimer = null;
    }
    searchDebounceTimer = setTimeout(() => {
      searchDebounceTimer = null;
      debouncedSearch.value = value;
      clampSelection();
    }, 120);
  });

  const activeCategory = computed(() =>
    category.categories.find((entry) => entry.id === selectedCategoryId.value),
  );

  /** 键盘循环切换分类用的完整顺序：history → 自定义分类 → automation。 */
  const allCategoryIds = computed(() => ["history", ...category.categories.map((entry) => entry.id), "automation"]);

  // 包装对象走 WeakMap 缓存（lib/clipViewItems）：底层条目不变则引用不变，
  // 避免每次重算生成全新对象导致全列表卡片重渲染。
  // 本地过滤走防抖搜索词 + 归一化外提（lib/clipSearch），见 debouncedSearch。
  const visibleItems = computed<ClipViewItem[]>(() => {
    const query = normalizeSearchQuery(debouncedSearch.value);
    const source =
      selectedCategoryId.value === "history"
        ? clips.value.map(historyViewItem)
        : category.categoryItems
            .filter((item) => item.categoryId === selectedCategoryId.value)
            .map(categoryViewItem);

    if (!query) return source;

    return source.filter((item) => clipMatchesNormalized(item, query));
  });

  const selectedItem = computed(() => visibleItems.value[selectedIndex.value]);

  /** load 与 applyCloudSnapshot 共用的快照装配；设置字段委托 settingsStore。 */
  function hydrateFromSnapshot(snapshot: AppSnapshot) {
    clips.value = snapshot.clips;
    hasMoreClips.value = snapshot.hasMoreClips;
    clipTotalCount.value = snapshot.clipTotalCount;
    visibleHistoryTotalCount.value = snapshot.clipTotalCount;
    clipTextCount.value = snapshot.clipTextCount;
    clipImageCount.value = snapshot.clipImageCount;
    category.categories = snapshot.categories;
    category.categoryItems = snapshot.categoryItems;
    isListening.value = snapshot.isListening;
    isAppendCopyEnabled.value = snapshot.isAppendCopyEnabled;
    settings.applySnapshotSettings(snapshot);
  }

  /** 分页响应的计数落地（reload/loadMore/backfill 共用）：徽章计数跟随搜索上下文，由后端随页返回。 */
  function applyClipPageCounts(page: ClipPage) {
    visibleHistoryTotalCount.value = page.totalCount;
    clipTotalCount.value = page.allCount;
    clipTextCount.value = page.textCount;
    clipImageCount.value = page.imageCount;
  }

  async function load() {
    // in-flight 复用：面板可见性与设备同步事件可能并发触发全量快照，
    // 合并为一次 IPC + 一次全量数组替换（此前 N 条设备事件 = N 次并发
    // 快照，互相 race）。
    if (loadInFlight) return loadInFlight;
    isLoading.value = true;
    error.value = null;

    const request = (async () => {
      try {
        const snapshot = await ipasteApi.snapshot();
        hydrateFromSnapshot(snapshot);

        if (!category.categories.some((entry) => entry.id === selectedCategoryId.value)) {
          selectedCategoryId.value = "history";
        }
        clampSelection();
      } catch (unknownError) {
        error.value = errorMessage(unknownError);
      } finally {
        isLoading.value = false;
      }
    })();
    loadInFlight = request.finally(() => {
      loadInFlight = null;
    });
    return loadInFlight;
  }

  // —— 历史分页 ——

  async function loadMoreClips() {
    if (fallbackGroups.value.length > 0) return;
    if (selectedCategoryId.value !== "history" || isLoadingMoreClips.value || !hasMoreClips.value) return;

    isLoadingMoreClips.value = true;
    try {
      const page = await ipasteApi.listClips(clips.value.length, CLIP_PAGE_SIZE, search.value, typeFilter.value);
      const existingIds = new Set(clips.value.map((clip) => clip.id));
      clips.value = [
        ...clips.value,
        ...page.clips.filter((clip) => !existingIds.has(clip.id)),
      ];
      hasMoreClips.value = page.hasMore;
      applyClipPageCounts(page);
      clampSelection();
    } catch (unknownError) {
      error.value = errorMessage(unknownError);
    } finally {
      isLoadingMoreClips.value = false;
    }
  }

  async function reloadClips() {
    const requestId = ++clipRequestId;

    try {
      const isHistorySearch = selectedCategoryId.value === "history" && search.value.trim() !== "";
      const result = isHistorySearch
        ? await ipasteApi.searchWithFallback(0, CLIP_PAGE_SIZE, search.value, typeFilter.value)
        : null;
      const page = result ? null : await ipasteApi.listClips(0, CLIP_PAGE_SIZE, search.value, typeFilter.value);
      if (requestId !== clipRequestId) return;

      if (result?.kind === "history") {
        clips.value = result.page.clips;
        hasMoreClips.value = result.page.hasMore;
        applyClipPageCounts(result.page);
        fallbackGroups.value = [];
      } else if (result?.kind === "categoryHits") {
        clips.value = [];
        hasMoreClips.value = false;
        visibleHistoryTotalCount.value = 0;
        clipTotalCount.value = 0;
        fallbackGroups.value = result.groups;
      } else if (page) {
        clips.value = page.clips;
        hasMoreClips.value = page.hasMore;
        applyClipPageCounts(page);
        fallbackGroups.value = [];
      }
      selectedIndex.value = 0;
    } catch (unknownError) {
      if (requestId === clipRequestId) {
        error.value = errorMessage(unknownError);
      }
    }
  }

  async function deleteClip(id: string) {
    await ipasteApi.deleteClip(id);
    const deleted = clips.value.find((clip) => clip.id === id);
    clips.value = clips.value.filter((clip) => clip.id !== id);
    delete qrSummaryByClipId.value[id];
    if (deleted) {
      clipTotalCount.value = Math.max(0, clipTotalCount.value - 1);
      visibleHistoryTotalCount.value = Math.max(0, visibleHistoryTotalCount.value - 1);
      if (deleted.clipType === "image") {
        clipImageCount.value = Math.max(0, clipImageCount.value - 1);
      } else {
        clipTextCount.value = Math.max(0, clipTextCount.value - 1);
      }
      await backfillClips();
    }
    clampSelection();
  }

  /**
   * 删除补位：已加载窗口少了条目且服务端还有下一页时，按缺口从下一页顶部取回，
   * 保持窗口条数不减。否则连续删除后窗口可能缩到 0，而剩余历史只能靠触底滚动
   * 加载——空列表无法触发滚动，后续记录就再也看不到了。
   */
  async function backfillClips() {
    if (fallbackGroups.value.length > 0 || !hasMoreClips.value) return;

    try {
      const page = await ipasteApi.listClips(clips.value.length, 1, search.value, typeFilter.value);
      const existingIds = new Set(clips.value.map((clip) => clip.id));
      clips.value = [...clips.value, ...page.clips.filter((clip) => !existingIds.has(clip.id))];
      hasMoreClips.value = page.hasMore;
      applyClipPageCounts(page);
    } catch (unknownError) {
      error.value = errorMessage(unknownError);
    }
  }

  async function clearHistory() {
    const deleted = await ipasteApi.clearClips();
    clips.value = [];
    qrSummaryByClipId.value = {};
    hasMoreClips.value = false;
    clipTotalCount.value = 0;
    visibleHistoryTotalCount.value = 0;
    clipTextCount.value = 0;
    clipImageCount.value = 0;
    selectedIndex.value = 0;
    return deleted;
  }

  function upsertClip(clip: ClipItem, totalCount?: number, wasInserted = false) {
    const hadClip = clips.value.some((item) => item.id === clip.id);
    const hasSearch = Boolean(search.value.trim());
    const matchesCurrentSearch = clipMatchesSearch(clip, search.value);
    // 与当前视图口径一致才进窗口：搜索词与类型筛选双重约束（类型筛选下非目标类型只记账不进列表）。
    const matchesCurrentView = (!hasSearch || matchesCurrentSearch) && clipMatchesTypeFilter(clip, typeFilter.value);

    if (matchesCurrentView) {
      // 不截断窗口：列表渲染已虚拟化（ClipListPane 只挂载视口内卡片），
      // 窗口长度由用户滚动驱动的分页决定。此前的 slice(0, 120) 会在滚深
      // 加载后遇到一次捕获就把列表突然打回 120 条。
      clips.value = [clip, ...clips.value.filter((item) => item.id !== clip.id)];
    }

    if (typeof totalCount === "number") {
      clipTotalCount.value = totalCount;
      if (!hasSearch) {
        visibleHistoryTotalCount.value = totalCount;
      } else if (wasInserted && clipMatchesSearch(clip, search.value)) {
        visibleHistoryTotalCount.value += 1;
      }
    } else if (!hadClip && !hasMoreClips.value) {
      clipTotalCount.value += 1;
      visibleHistoryTotalCount.value += 1;
    }
    // 徽章计数跟随搜索上下文（不含类型筛选）：新条目匹配搜索即计入对应分段。
    if (wasInserted && matchesCurrentSearch) {
      if (clip.clipType === "image") {
        clipImageCount.value += 1;
      } else {
        clipTextCount.value += 1;
      }
    }
    if (!hasSearch) {
      hasMoreClips.value = hasMoreClips.value || clips.value.length >= CLIP_PAGE_SIZE;
    }
    if (selectedCategoryId.value === "history") {
      selectedIndex.value = 0;
    }
  }

  // —— 分类 ——（数据 CRUD 在 categoryStore；选择/计数等面板编排留在本层包装）

  async function createCategory(name: string, options: { select?: boolean } = {}) {
    const created = await category.createCategory(name);
    if (options.select ?? true) {
      selectedCategoryId.value = created.id;
      selectedIndex.value = 0;
    }
    return created;
  }

  async function createCategoryWithClip(name: string, clipId: string, options: { select?: boolean } = {}) {
    const { category: created, item } = await category.createCategoryWithClip(name, clipId);
    clips.value = clips.value.map((clip) =>
      clip.id === clipId ? { ...clip, favoriteCount: clip.favoriteCount + 1 } : clip,
    );
    if (options.select ?? true) {
      selectedCategoryId.value = created.id;
      selectedIndex.value = 0;
      fallbackGroups.value = [];
    }
    return { category: created, item };
  }

  async function renameCategory(target: Category, name: string) {
    await category.renameCategory(target, name);
  }

  async function updateCategoryColor(target: Category, color: string) {
    await category.updateCategoryColor(target, color);
  }

  async function deleteCategory(id: string) {
    await category.deleteCategory(id);
    selectedCategoryId.value = "history";
    selectedIndex.value = 0;
    fallbackGroups.value = [];
  }

  async function addToCategory(clipId: string, categoryId: string) {
    const { created } = await category.addToCategory(clipId, categoryId);
    if (created) {
      clips.value = clips.value.map((clip) =>
        clip.id === clipId ? { ...clip, favoriteCount: clip.favoriteCount + 1 } : clip,
      );
    }
  }

  async function removeCategoryItem(id: string) {
    await category.removeCategoryItem(id);
    clampSelection();
  }

  async function reorderCategories(categoryIds: string[]) {
    await category.reorderCategories(categoryIds);
  }

  /** 条目重排与选中恢复强耦合（选中键随乐观顺序移动），整体留在本 store。 */
  async function reorderCategoryItems(categoryId: string, itemIds: string[]) {
    const targetItems = category.categoryItems.filter((item) => item.categoryId === categoryId);
    if (itemIds.length !== targetItems.length) return;

    const previous = category.categoryItems;
    const selectedItemKey = selectedItem.value?.collection === "category" ? contextItemKey(selectedItem.value) : null;
    category.categoryItems = orderCategoryItemsByIds(previous, categoryId, itemIds);
    restoreCategorySelection(selectedItemKey);

    try {
      category.categoryItems = await ipasteApi.reorderCategoryItems(categoryId, itemIds);
      restoreCategorySelection(selectedItemKey);
      sync.syncCloudInBackground();
    } catch (unknownError) {
      category.categoryItems = previous;
      restoreCategorySelection(selectedItemKey);
      showError(unknownError);
      throw unknownError;
    }
  }

  // —— 条目操作与面板命令 ——

  async function renameClip(item: ClipViewItem, displayName: string | null) {
    const next = await ipasteApi.renameClip(item.id, item.collection, displayName);
    // 浏览器 dev 下 mock 未命中时后端返回 undefined；Tauri 下命令成功必有结果。
    if (!next) return;
    patchItem(item.collection, next);
    if (item.collection === "category") {
      sync.syncCloudInBackground();
    }
  }

  async function updateClipContent(item: ClipViewItem, text: string) {
    const next = await ipasteApi.updateClipContent(item.id, item.collection, text);
    // 浏览器 dev 下 mock 未命中时后端返回 undefined；Tauri 下命令成功必有结果。
    if (!next) return next;
    patchItem(item.collection, next);
    if (item.collection === "category") {
      sync.syncCloudInBackground();
    }
    return next;
  }

  async function applySelected() {
    if (!selectedItem.value) return;
    try {
      await ipasteApi.applyClip(
        originalClipId(selectedItem.value),
        selectedItem.value.clipType,
        selectedItem.value.text,
      );
    } catch (unknownError) {
      showError(unknownError);
    }
  }

  async function applyItem(item: ClipViewItem) {
    try {
      await ipasteApi.applyClip(originalClipId(item), item.clipType, item.text);
    } catch (unknownError) {
      showError(unknownError);
    }
  }

  async function copyItem(item: ClipViewItem) {
    await ipasteApi.copyClip(item.clipType, item.text);
  }

  async function setAppendCopyEnabled(enabled: boolean) {
    try {
      isAppendCopyEnabled.value = await ipasteApi.setAppendCopyEnabled(enabled);
    } catch (unknownError) {
      showError(unknownError);
      throw unknownError;
    }
  }

  async function toggleAppendCopy() {
    await setAppendCopyEnabled(!isAppendCopyEnabled.value);
  }

  async function hidePanel() {
    await ipasteApi.hidePanel();
  }

  async function showSettings() {
    await ipasteApi.showSettings();
  }

  function patchItem(collection: "history" | "category", item: ClipItem | CategoryItem) {
    if (collection === "history") {
      const clip = item as ClipItem;
      const hasClip = clips.value.some((entry) => entry.id === clip.id);
      if (hasClip) {
        clips.value = clips.value.map((entry) => (entry.id === clip.id ? clip : entry));
      } else if (clipMatchesSearch(clip, search.value) && clipMatchesTypeFilter(clip, typeFilter.value)) {
        // 与 upsertClip 一致：不截断窗口（渲染已虚拟化，窗口长度由分页驱动）。
        clips.value = [clip, ...clips.value];
      }
      return;
    }

    category.patchCategoryItem(item as CategoryItem);
  }

  // —— 事件落库动作（useAppEvents 调用；内部记账字段不再暴露给事件层直写）——

  /** clipboard-captured 事件的落库入口。 */
  function applyCaptured(payload: CapturedEvent) {
    upsertClip(payload.clip, payload.clipTotalCount, payload.wasInserted);
  }

  /** clip-qr-detected 后台扫描事件落库入口（只写内存映射）。 */
  function applyClipQrDetected(payload: ClipQrDetected) {
    if (payload.count <= 0) {
      delete qrSummaryByClipId.value[payload.clipId];
      return;
    }
    qrSummaryByClipId.value[payload.clipId] = payload;
  }

  /** 将按需扫描结果回填到内存摘要映射（右键菜单/查看器反哺卡片角标）。 */
  function setClipQrSummaryFromResult(clipId: string, codes: readonly QrCodeItem[]) {
    const summary = buildClipQrSummary(clipId, codes);
    if (!summary) {
      delete qrSummaryByClipId.value[clipId];
      return;
    }
    qrSummaryByClipId.value[clipId] = summary;
  }

  /** clip-updated 事件的落库入口：合并来源先移除旧条目并递减计数，再 patch 新条目。 */
  function applyClipUpdate(payload: ClipUpdatedEvent) {
    if (payload.mergedFromId && payload.mergedFromId !== payload.item.id) {
      if (payload.collection === "history") {
        clips.value = clips.value.filter((clip) => clip.id !== payload.mergedFromId);
        delete qrSummaryByClipId.value[payload.mergedFromId];
        clipTotalCount.value = Math.max(0, clipTotalCount.value - 1);
        visibleHistoryTotalCount.value = Math.max(0, visibleHistoryTotalCount.value - 1);
        // 合并入口只有追加复制（纯文本），被合并条目恒为文本类。
        clipTextCount.value = Math.max(0, clipTextCount.value - 1);
      } else {
        category.categoryItems = category.categoryItems.filter((item) => item.id !== payload.mergedFromId);
      }
    }
    patchItem(payload.collection, payload.item);
    if (payload.collection === "category") {
      sync.syncCloudInBackground();
    }
  }

  // —— 云同步 ——（执行与计时器在 cloudSyncStore；快照落地留在本 store）

  async function applyCloudSnapshot() {
    const snapshot = await ipasteApi.syncCloudNow();
    hydrateFromSnapshot(snapshot);
    clampSelection();
  }

  // —— 选择与导航 ——

  function selectCategory(id: string) {
    selectedCategoryId.value = id;
    selectedIndex.value = 0;
    fallbackGroups.value = [];
    if (id === "history") {
      // 面板打开路径：load() 的全量快照正落地，其中已含 history 第一页
      // （无搜索/筛选时与 reloadClips 拉取的内容相同）——跳过重复请求，
      // 消除"面板打开双重取数"。用户主动点击分类栏时无 in-flight 加载，
      // 行为与此前一致。
      if (loadInFlight) return;
      void reloadClips();
    }
  }

  // —— 历史类型筛选（全部/文本/图片）——

  function selectTypeFilter(next: ClipTypeFilter) {
    if (next === typeFilter.value) return;
    typeFilter.value = next;
    selectedIndex.value = 0;
    fallbackGroups.value = [];
    if (selectedCategoryId.value === "history") {
      void reloadClips();
    }
  }

  /** Ctrl/Cmd+G 循环切换：all → text → image → all（Shift 反向）。 */
  function cycleTypeFilter(delta: number) {
    const length = TYPE_FILTER_CYCLE.length;
    const current = TYPE_FILTER_CYCLE.indexOf(typeFilter.value);
    const next = TYPE_FILTER_CYCLE[(current + delta + length) % length] ?? "all";
    selectTypeFilter(next);
  }

  /** 面板关闭时复位筛选（与 clearSearch 同节奏）：重新打开始终回到完整历史。 */
  function resetTypeFilter() {
    if (typeFilter.value === "all") return;
    typeFilter.value = "all";
  }

  function clearSearch() {
    if (!search.value) return;

    search.value = "";
    // 清空同步落地防抖词：否则列表会保持过滤态 120ms，Esc 的反馈变钝。
    if (searchDebounceTimer !== null) {
      clearTimeout(searchDebounceTimer);
      searchDebounceTimer = null;
    }
    debouncedSearch.value = "";
    fallbackGroups.value = [];
    selectedIndex.value = 0;
  }

  function activatePanelDefault() {
    if (settings.panelOpenBehavior === "history" || !category.categories.some((entry) => entry.id === selectedCategoryId.value)) {
      selectCategory("history");
      return;
    }

    selectedIndex.value = 0;
  }

  function moveSelection(delta: number) {
    selectedIndex.value = moveIndex(selectedIndex.value, delta, visibleItems.value.length);
  }

  function setSelectedIndex(index: number) {
    selectedIndex.value = index;
  }

  function clampSelection() {
    selectedIndex.value = clampIndex(selectedIndex.value, visibleItems.value.length);
  }

  function restoreCategorySelection(itemKey: string | null) {
    const index = itemKey ? indexForKey(visibleItems.value, contextItemKey, itemKey) : -1;
    if (index >= 0) {
      selectedIndex.value = index;
      return;
    }

    clampSelection();
  }

  return {
    clips,
    selectedCategoryId,
    selectedIndex,
    search,
    isListening,
    isAppendCopyEnabled,
    isLoading,
    isLoadingMoreClips,
    hasMoreClips,
    fallbackGroups,
    clipTotalCount,
    visibleHistoryTotalCount,
    typeFilter,
    clipTextCount,
    clipImageCount,
    qrSummaryByClipId,
    error,
    activeCategory,
    visibleItems,
    selectedItem,
    allCategoryIds,
    load,
    reloadClips,
    loadMoreClips,
    createCategory,
    createCategoryWithClip,
    renameCategory,
    updateCategoryColor,
    deleteCategory,
    addToCategory,
    reorderCategories,
    reorderCategoryItems,
    removeCategoryItem,
    deleteClip,
    clearHistory,
    renameClip,
    updateClipContent,
    applySelected,
    applyItem,
    copyItem,
    setAppendCopyEnabled,
    toggleAppendCopy,
    hidePanel,
    showSettings,
    selectCategory,
    selectTypeFilter,
    cycleTypeFilter,
    resetTypeFilter,
    clearSearch,
    activatePanelDefault,
    moveSelection,
    setSelectedIndex,
    clampSelection,
    upsertClip,
    patchItem,
    applyCaptured,
    applyClipQrDetected,
    setClipQrSummaryFromResult,
    applyClipUpdate,
    closePanelRequested,
  };
});
