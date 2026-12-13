import { beforeEach, describe, expect, it, vi } from "vitest";
import { createPinia, setActivePinia } from "pinia";
import type { ClipViewItem, QrCodeItem } from "../types";

const detectImageQrCodesMock = vi.fn();
const copyClipMock = vi.fn();
const openQrUrlMock = vi.fn();
const addTextToCategoryMock = vi.fn();
const createCategoryWithTextMock = vi.fn();
const deviceListMock = vi.fn();

vi.mock("../lib/env", () => ({ isTauri: false }));
vi.mock("../lib/ipasteApi", () => ({
  ipasteApi: {
    detectImageQrCodes: detectImageQrCodesMock,
    copyClip: copyClipMock,
    openQrUrl: openQrUrlMock,
    addTextToCategory: addTextToCategoryMock,
    createCategoryWithText: createCategoryWithTextMock,
    deviceList: deviceListMock,
    listClips: vi.fn().mockResolvedValue({
      clips: [],
      hasMore: false,
      totalCount: 0,
      allCount: 0,
      textCount: 0,
      imageCount: 0,
    }),
  },
}));

const { useIpasteStore } = await import("../stores/ipasteStore");
const { useCategoryStore } = await import("../stores/categoryStore");
const { useUiStore } = await import("../stores/uiStore");
const { useClipContextMenu } = await import("./useClipContextMenu");

function makeImageItem(id: string, text = "/tmp/clip-images/qr.png"): ClipViewItem {
  return {
    id,
    collection: "history",
    clipType: "image",
    contentHash: `hash-${id}`,
    displayName: null,
    previewText: "Image",
    text,
    sourceApp: "Preview",
    lastCapturedAt: "2026-12-13T10:00:00Z",
    favoriteCount: 0,
    isPinned: false,
  };
}

function makeUrlQr(): QrCodeItem {
  return {
    rawText: "https://cdn.example.com/releases/app.apk",
    kind: "url",
    urlInfo: {
      normalizedUrl: "https://cdn.example.com/releases/app.apk",
      scheme: "https",
      host: "cdn.example.com",
      fileName: "app.apk",
      warnings: ["executableDownload"],
    },
    wifiInfo: null,
    bounds: null,
  };
}

async function flushPromises() {
  await Promise.resolve();
  await Promise.resolve();
}

beforeEach(() => {
  setActivePinia(createPinia());
  vi.clearAllMocks();
  detectImageQrCodesMock.mockResolvedValue({ codes: [], durationMs: 2 });
  copyClipMock.mockResolvedValue(undefined);
  openQrUrlMock.mockResolvedValue(undefined);
  addTextToCategoryMock.mockResolvedValue({
    id: "cat-item-1",
    categoryId: "cat-1",
    clipSnapshotId: "snap-1",
    clipType: "link",
    contentHash: "hash-url",
    displayName: "cdn.example.com/app.apk",
    previewText: "https://cdn.example.com/releases/app.apk",
    text: "https://cdn.example.com/releases/app.apk",
    sourceApp: null,
    createdAt: "2026-12-13T10:00:00Z",
    sortOrder: 0,
    syncState: "local",
  });
  createCategoryWithTextMock.mockResolvedValue({
    category: { id: "cat-new", name: "新分类", color: "#0D9488", sortOrder: 1 },
    item: {
      id: "cat-item-2",
      categoryId: "cat-new",
      clipSnapshotId: "snap-2",
      clipType: "link",
      contentHash: "hash-url",
      displayName: "cdn.example.com/app.apk",
      previewText: "https://cdn.example.com/releases/app.apk",
      text: "https://cdn.example.com/releases/app.apk",
      sourceApp: null,
      createdAt: "2026-12-13T10:00:00Z",
      sortOrder: 0,
      syncState: "local",
    },
  });
});

describe("useClipContextMenu 二维码按需检测与动作", () => {
  it("打开图片条目右键菜单时按需扫描并反哺 store.qrSummaryByClipId，跳过非图片与 data URL", async () => {
    const store = useIpasteStore();
    const menu = useClipContextMenu(store, { onStartRename: vi.fn() });
    const urlQr = makeUrlQr();
    detectImageQrCodesMock.mockResolvedValueOnce({ codes: [urlQr], durationMs: 5 });

    const imgItem = makeImageItem("clip-img-1");
    menu.openClipContextMenu({ item: imgItem, index: 0, x: 100, y: 120 });
    await flushPromises();

    expect(detectImageQrCodesMock).toHaveBeenCalledWith("/tmp/clip-images/qr.png");
    expect(menu.contextQrCodes.value).toEqual([urlQr]);
    expect(store.qrSummaryByClipId["clip-img-1"]).toEqual({
      clipId: "clip-img-1",
      count: 1,
      primaryKind: "url",
      primaryText: urlQr.rawText,
      primaryHost: "cdn.example.com",
    });

    detectImageQrCodesMock.mockClear();
    menu.openClipContextMenu({
      item: makeImageItem("clip-data", "data:image/png;base64,AAAA"),
      index: 1,
      x: 100,
      y: 120,
    });
    await flushPromises();
    expect(detectImageQrCodesMock).not.toHaveBeenCalled();
    expect(menu.contextQrCodes.value).toEqual([]);
  });

  it("菜单关闭后到达的过期扫描结果不会回写 contextQrCodes", async () => {
    const store = useIpasteStore();
    const menu = useClipContextMenu(store, { onStartRename: vi.fn() });
    let resolveScan!: (value: { codes: QrCodeItem[]; durationMs: number }) => void;
    detectImageQrCodesMock.mockReturnValueOnce(
      new Promise((resolve) => {
        resolveScan = resolve;
      }),
    );

    menu.openClipContextMenu({ item: makeImageItem("clip-late"), index: 0, x: 20, y: 20 });
    menu.close();
    resolveScan({ codes: [makeUrlQr()], durationMs: 3 });
    await flushPromises();

    expect(menu.contextQrCodes.value).toEqual([]);
    expect(store.qrSummaryByClipId["clip-late"]).toBeUndefined();
  });

  it("打开链接先关菜单并进入确认弹窗态，确认后调 openQrUrl；非 http/https 不进入确认态", async () => {
    const store = useIpasteStore();
    const menu = useClipContextMenu(store, { onStartRename: vi.fn() });
    const urlQr = makeUrlQr();

    menu.openClipContextMenu({ item: makeImageItem("clip-open"), index: 0, x: 20, y: 20 });
    menu.requestOpenContextQrUrl(urlQr);

    expect(menu.contextMenu.value).toBeNull();
    expect(menu.pendingOpenQrCode.value).toEqual(urlQr);
    expect(openQrUrlMock).not.toHaveBeenCalled();

    await menu.confirmOpenContextQrUrl();
    expect(menu.pendingOpenQrCode.value).toBeNull();
    expect(openQrUrlMock).toHaveBeenCalledWith("https://cdn.example.com/releases/app.apk");

    menu.requestOpenContextQrUrl({
      rawText: "intent://scan/#Intent",
      kind: "otherScheme",
      urlInfo: null,
      wifiInfo: null,
      bounds: null,
    });
    expect(menu.pendingOpenQrCode.value).toBeNull();
  });

  it("复制二维码内容与收藏到已有/新建分类均走文本路径并弹 toast，不污染 clips 表", async () => {
    const store = useIpasteStore();
    const categoryStore = useCategoryStore();
    const uiStore = useUiStore();
    categoryStore.categories = [{
      id: "cat-1",
      name: "常用下载",
      color: "#0D9488",
      sortOrder: 0,
      createdAt: "2026-12-13T10:00:00Z",
      updatedAt: "2026-12-13T10:00:00Z",
    }];
    const toastSpy = vi.spyOn(uiStore, "pushToast");

    const onOpenViewer = vi.fn();
    const menu = useClipContextMenu(store, { onStartRename: vi.fn(), onOpenViewer });
    const urlQr = makeUrlQr();

    await menu.copyContextQrCode(urlQr);
    expect(copyClipMock).toHaveBeenCalledWith("link", urlQr.rawText);
    expect(toastSpy).toHaveBeenCalledTimes(1);

    await menu.saveContextQrToCategory("cat-1", urlQr);
    expect(addTextToCategoryMock).toHaveBeenCalledWith("cat-1", urlQr.rawText, "cdn.example.com/app.apk");
    expect(store.clips).toEqual([]);

    await menu.createCategoryForContextQr(urlQr);
    expect(createCategoryWithTextMock).toHaveBeenCalledWith(
      expect.any(String),
      expect.any(String),
      urlQr.rawText,
      "cdn.example.com/app.apk",
    );
    expect(store.selectedCategoryId).toBe("cat-new");
    expect(menu.editingCategoryId.value).toBe("cat-new");

    const imgItem = makeImageItem("clip-multi");
    menu.openClipContextMenu({ item: imgItem, index: 0, x: 10, y: 10 });
    await menu.viewAllContextQrCodes();
    expect(onOpenViewer).toHaveBeenCalledWith(imgItem);
  });
});
