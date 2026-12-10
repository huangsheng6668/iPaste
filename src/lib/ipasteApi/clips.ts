import { callStrict } from "./call";
import type {
  AppSnapshot,
  CategoryHitGroup,
  CategoryItem,
  ClipItem,
  ClipPage,
  ClipTypeFilter,
  ClipUpdate,
  ClipViewItem,
  ClipViewerHandoff,
  SearchResult,
} from "../../types";
import { clipMatchesSearch, clipMatchesTypeFilter } from "../clipSearch";
import { isTauri } from "../env";
import { writeStored } from "../../platform/storage";
import { call } from "./call";
import { mockCategories, mockCategoryItems, mockClips, mockSnapshot } from "./mockBackend";

/** 浏览器 dev 下的徽章计数：与 Rust clip_type_counts_with_conn 同口径（跟随搜索、不含类型筛选）。 */
function mockTypeCounts(searchSource: ClipItem[]) {
  return {
    textCount: searchSource.filter((item) => item.clipType !== "image").length,
    imageCount: searchSource.filter((item) => item.clipType === "image").length,
  };
}

/** 剪贴板历史域：快照引导、分页/搜索、条目编辑与删除、复制与回贴、主面板与放大预览窗口。 */
export const clipsApi = {
  snapshot() {
    return call<AppSnapshot>("get_snapshot", undefined, mockSnapshot);
  },
  /** 放大预览窗按 id 取单条（Tauri 下窗口交接只带 id，见 openClipViewer）。 */
  getClipItem(id: string, collection: "history" | "category") {
    const fallback = collection === "history"
      ? mockClips.find((item) => item.id === id)
      : mockCategoryItems.find((item) => item.id === id);
    return call<ClipUpdate | undefined>("get_clip_item", { id, collection }, fallback as ClipUpdate | undefined);
  },
  listClips(offset = 0, limit = 20, search = "", typeFilter: ClipTypeFilter = "all") {
    const query = search.trim().toLowerCase();
    const searchSource = query
      ? mockClips.filter((item) => clipMatchesSearch(item, search))
      : mockClips;
    const source = searchSource.filter((item) => clipMatchesTypeFilter(item, typeFilter));
    return call<ClipPage>("list_clips", { offset, limit, search, typeFilter }, {
      clips: source.slice(offset, offset + limit),
      hasMore: offset + limit < source.length,
      totalCount: source.length,
      allCount: mockClips.length,
      ...mockTypeCounts(searchSource),
    });
  },
  searchWithFallback(offset = 0, limit = 20, search = "", typeFilter: ClipTypeFilter = "all") {
    const query = search.trim().toLowerCase();
    const searchSource = query
      ? mockClips.filter((item) => clipMatchesSearch(item, search))
      : mockClips;
    const matchedClips = searchSource.filter((item) => clipMatchesTypeFilter(item, typeFilter));
    if (matchedClips.length > 0) {
      return call<SearchResult>("search_with_fallback", { offset, limit, search, typeFilter }, {
        kind: "history",
        page: {
          clips: matchedClips.slice(offset, offset + limit),
          hasMore: offset + limit < matchedClips.length,
          totalCount: matchedClips.length,
          allCount: mockClips.length,
          ...mockTypeCounts(searchSource),
        },
      });
    }
    const groups: CategoryHitGroup[] = [];
    for (const cat of mockCategories) {
      const items = mockCategoryItems.filter(
        (item) =>
          item.categoryId === cat.id &&
          clipMatchesSearch(item, search) &&
          clipMatchesTypeFilter(item, typeFilter),
      );
      if (items.length > 0) groups.push({ category: cat, items });
    }
    return call<SearchResult>("search_with_fallback", { offset, limit, search, typeFilter }, { kind: "categoryHits", groups });
  },
  deleteClip(id: string) {
    if (!isTauri) {
      const index = mockClips.findIndex((item) => item.id === id);
      if (index >= 0) mockClips.splice(index, 1);
    }
    return call<void>("delete_clip", { id });
  },
  clearClips() {
    if (!isTauri) {
      const count = mockClips.length;
      mockClips.splice(0, mockClips.length);
      return Promise.resolve(count);
    }
    return callStrict<number>("clear_clips");
  },
  renameClip(id: string, collection: "history" | "category", displayName: string | null) {
    const normalizedName = displayName?.trim() || null;
    const fallback =
      collection === "history"
        ? mockClips.find((item) => item.id === id)
        : mockCategoryItems.find((item) => item.id === id);
    return call<ClipItem | CategoryItem | undefined>(
      "rename_clip",
      { id, collection, displayName: normalizedName },
      fallback ? { ...fallback, displayName: normalizedName } : undefined,
    );
  },
  updateClipContent(id: string, collection: "history" | "category", text: string) {
    const fallback =
      collection === "history"
        ? mockClips.find((item) => item.id === id)
        : mockCategoryItems.find((item) => item.id === id);
    return call<ClipItem | CategoryItem | undefined>(
      "update_clip_content",
      { id, collection, text },
      fallback ? { ...fallback, text, previewText: previewText(text) } : undefined,
    );
  },
  copyClip(clipType: string, text: string) {
    if (!isTauri && navigator.clipboard && clipType !== "image") {
      return navigator.clipboard.writeText(text);
    }
    return call<void>("copy_clip", { clipType, text });
  },
  showPanel() {
    return call<void>("show_panel");
  },
  hidePanel() {
    return call<void>("hide_panel");
  },
  applyClip(id: string, clipType: string, text: string) {
    return call<void>("apply_clip", { id, clipType, text });
  },
  closeClipViewer(label: string) {
    return call<void>("close_clip_viewer", { label });
  },
  openClipViewer(item: ClipViewItem, originalClipId: string, autoRecognize = false) {
    const label = `clip-viewer-${Date.now()}-${crypto.randomUUID().slice(0, 8)}`;
    // Tauri 下交接只带 id：全文由 get_clip_item 取，避免把大文本整份写进
    // localStorage——配额耗尽后写入会被静默吞掉，查看器只能显示「载荷已过期」。
    // 浏览器 dev 没有后端可查，仍把 item 一并带上（窗口按同格式解析）。
    const handoff: ClipViewerHandoff = {
      label,
      itemId: item.id,
      originalClipId,
      collection: item.collection,
      item: isTauri ? undefined : item,
    };
    writeStored(clipViewerStorageKey(label), JSON.stringify(handoff));

    const recognizeParam = autoRecognize ? "&auto-recognize=1" : "";
    if (!isTauri) {
      window.open(
        `${window.location.origin}${window.location.pathname}?window=clip-viewer&label=${encodeURIComponent(label)}${recognizeParam}`,
        label,
        "width=840,height=620",
      );
      return Promise.resolve();
    }

    return callStrict<void>("open_clip_viewer", {
      label,
      title: item.displayName?.trim() || item.previewText || "iPaste",
      autoRecognize,
    });
  },
};

export function clipViewerStorageKey(label: string) {
  return `ipaste.clipViewer.${label}`;
}

function previewText(text: string) {
  return text.split(/\s+/).filter(Boolean).join(" ").slice(0, 180);
}
