// 图片查看器的二维码接线：用真实样本（汽车之家下载页截图）的识别结果驱动窗口，
// 守护「自动扫描 → 浮层 → 工具栏开关 → 确认弹窗」整条链路；重点是确认弹窗打开时
// Esc 只关弹窗、不关窗口（宿主的键盘监听在 document 捕获阶段，会先于弹窗收到按键）。
import { beforeEach, describe, expect, it, vi } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";
import { createPinia, setActivePinia } from "pinia";

vi.mock("../lib/ipasteApi", () => ({
  ipasteApi: {
    snapshot: vi.fn(async () => {
      throw new Error("probe: no snapshot");
    }),
    listClips: vi.fn(),
    getClipItem: vi.fn(),
    recognizeImageText: vi.fn(async () => ({ text: "", engine: "local", language: "auto", words: [] })),
    detectImageQrCodes: vi.fn(),
    openQrUrl: vi.fn(async () => undefined),
    copyClip: vi.fn(async () => undefined),
    addTextToCategory: vi.fn(),
    createCategoryWithText: vi.fn(),
    openClipViewer: vi.fn(),
    closeClipViewer: vi.fn(),
  },
  clipViewerStorageKey: (label: string) => `ipaste.clipViewer.${label}`,
}));

const { ipasteApi } = await import("../lib/ipasteApi");
const ClipViewerWindow = (await import("./ClipViewerWindow.vue")).default;

const SAMPLE = {
  rawText: "http://athm.cn/XpSL4Dc",
  kind: "url" as const,
  urlInfo: {
    normalizedUrl: "http://athm.cn/XpSL4Dc",
    scheme: "http",
    host: "athm.cn",
    fileName: null,
    warnings: ["insecureHttp" as const],
  },
  wifiInfo: null,
  bounds: { left: 0.1005, top: 0.3376, width: 0.8519, height: 0.5967 },
};

function installStorage(initial: Record<string, string>) {
  const map = new Map(Object.entries(initial));
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => map.get(key) ?? null,
    setItem: (key: string, value: string) => void map.set(key, value),
    removeItem: (key: string) => void map.delete(key),
  });
}

describe("ClipViewerWindow 二维码接线", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    setActivePinia(createPinia());
    const item = {
      id: "clip-1",
      collection: "history" as const,
      clipType: "image" as const,
      contentHash: "abc",
      displayName: null,
      previewText: "",
      text: "/data/clip-images/abc.png",
      sourceApp: null,
      lastCapturedAt: new Date().toISOString(),
      favoriteCount: 0,
      isPinned: false,
    };
    installStorage({
      "ipaste.clipViewer.probe": JSON.stringify({
        label: "probe",
        itemId: "clip-1",
        originalClipId: "clip-1",
        collection: "history",
        item,
      }),
    });
    window.history.replaceState({}, "", "/?label=probe");
    vi.mocked(ipasteApi.detectImageQrCodes).mockResolvedValue({ codes: [SAMPLE], durationMs: 82 });
  });

  it("shows QR panel, toggles it, confirms open, and guards Esc", async () => {
    const closeSpy = vi.spyOn(window, "close").mockImplementation(() => undefined);
    const wrapper = mount(ClipViewerWindow, { attachTo: document.body, global: { plugins: [createPinia()] } });
    await flushPromises();
    await flushPromises();

    const errorBox = wrapper.find(".viewer-error");
    expect(errorBox.exists(), errorBox.exists() ? errorBox.text() : "").toBe(false);
    expect(ipasteApi.detectImageQrCodes).toHaveBeenCalledWith("/data/clip-images/abc.png");
    const panel = wrapper.find(".viewer-image-qr-panel");
    expect(panel.exists()).toBe(true);
    expect(panel.text()).toContain("athm.cn");
    expect(wrapper.findAll(".viewer-image-qr-box")).toHaveLength(1);
    expect(wrapper.find(".viewer-qr-toggle-button").exists()).toBe(true);

    // 工具栏开关：折叠 / 展开
    await wrapper.find(".viewer-qr-toggle-button").trigger("click");
    await flushPromises();
    expect(wrapper.find(".viewer-image-qr-panel").exists()).toBe(false);
    await wrapper.find(".viewer-qr-toggle-button").trigger("click");
    await flushPromises();
    expect(wrapper.find(".viewer-image-qr-panel").exists()).toBe(true);

    // 复制链接 → copyClip("link", url)
    const copyButtons = wrapper.findAll(".qr-item-actions .qr-btn").filter((b) => !b.classes().includes("qr-btn-primary") && !b.classes().includes("qr-category-picker"));
    expect(copyButtons).toHaveLength(1);
    await copyButtons[0].trigger("click");
    await flushPromises();
    expect(ipasteApi.copyClip).toHaveBeenCalledWith("link", "http://athm.cn/XpSL4Dc");

    // 打开链接 → 确认弹窗 → Esc 只关弹窗
    await wrapper.find(".qr-btn-primary").trigger("click");
    await flushPromises();
    expect(wrapper.find(".qr-confirm-dialog").exists()).toBe(true);
    expect(wrapper.find(".qr-warnings").exists()).toBe(true);
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    await flushPromises();
    expect(wrapper.find(".qr-confirm-dialog").exists()).toBe(false);
    expect(closeSpy).not.toHaveBeenCalled();
    expect(ipasteApi.openQrUrl).not.toHaveBeenCalled();

    // 再次打开并确认
    await wrapper.find(".qr-btn-primary").trigger("click");
    await flushPromises();
    await wrapper.find(".qr-confirm-open-btn").trigger("click");
    await flushPromises();
    expect(ipasteApi.openQrUrl).toHaveBeenCalledTimes(1);
    expect(ipasteApi.openQrUrl).toHaveBeenCalledWith("http://athm.cn/XpSL4Dc");
    expect(wrapper.find(".qr-confirm-dialog").exists()).toBe(false);

    wrapper.unmount();
    closeSpy.mockRestore();
  });
});
