import { describe, expect, it } from "vitest";
import { mount } from "@vue/test-utils";
import ClipCard from "./ClipCard.vue";
import ClipContextMenu from "./ClipContextMenu.vue";
import type { ClipQrDetected, ClipViewItem, QrCodeItem } from "../types";

const IMAGE_ITEM: ClipViewItem = {
  id: "clip-img-1",
  collection: "history",
  clipType: "image",
  contentHash: "hash-img-1",
  displayName: null,
  previewText: "Image",
  text: "/tmp/clip-images/qr.png",
  sourceApp: "Preview",
  lastCapturedAt: "2026-12-13T10:00:00Z",
  favoriteCount: 0,
  isPinned: false,
};

const TEXT_ITEM: ClipViewItem = {
  ...IMAGE_ITEM,
  id: "clip-txt-1",
  clipType: "text",
  text: "hello world",
  previewText: "hello world",
};

const URL_QR: QrCodeItem = {
  rawText: "https://cdn.example.com/app.apk",
  kind: "url",
  urlInfo: {
    normalizedUrl: "https://cdn.example.com/app.apk",
    scheme: "https",
    host: "cdn.example.com",
    fileName: "app.apk",
    warnings: ["executableDownload"],
  },
  wifiInfo: null,
  bounds: null,
};

const WIFI_QR: QrCodeItem = {
  rawText: "WIFI:T:WPA;S:LabWiFi;P:secret123;;",
  kind: "wifi",
  urlInfo: null,
  wifiInfo: { ssid: "LabWiFi", security: "WPA", password: "secret123" },
  bounds: null,
};

describe("ClipCard 二维码角标", () => {
  it("图片条目有 qrSummary 时展示极简角标与含域名的 tooltip，多码展示数量", () => {
    const summary: ClipQrDetected = {
      clipId: IMAGE_ITEM.id,
      count: 2,
      primaryKind: "url",
      primaryText: URL_QR.rawText,
      primaryHost: "cdn.example.com",
    };

    const wrapper = mount(ClipCard, {
      props: {
        item: IMAGE_ITEM,
        index: 0,
        selected: false,
        categoryTags: [],
        editingName: null,
        reorderEnabled: false,
        qrSummary: summary,
      },
    });

    const badge = wrapper.find(".clip-mini-card-qr-badge");
    expect(badge.exists()).toBe(true);
    expect(badge.text()).toBe("2");
    expect(badge.attributes("title")).toContain("cdn.example.com");
    wrapper.unmount();
  });

  it("非图片条目或无 qrSummary 时不展示二维码角标", () => {
    const wrapper = mount(ClipCard, {
      props: {
        item: TEXT_ITEM,
        index: 0,
        selected: false,
        categoryTags: [],
        editingName: null,
        reorderEnabled: false,
        qrSummary: {
          clipId: TEXT_ITEM.id,
          count: 1,
          primaryKind: "url",
          primaryText: URL_QR.rawText,
          primaryHost: "cdn.example.com",
        },
      },
    });

    expect(wrapper.find(".clip-mini-card-qr-badge").exists()).toBe(false);
    wrapper.unmount();
  });
});

describe("ClipContextMenu 二维码菜单项", () => {
  it("单个 URL + 多码时展示复制链接、打开链接、收藏到分类与查看全部并转发事件", async () => {
    const wrapper = mount(ClipContextMenu, {
      props: {
        contextMenu: { item: IMAGE_ITEM, index: 0, x: 50, y: 50 },
        categories: [{
          id: "cat-1",
          name: "APK",
          color: "#0D9488",
          sortOrder: 0,
          createdAt: "2026-12-13T10:00:00Z",
          updatedAt: "2026-12-13T10:00:00Z",
        }],
        deleteLabel: "删除",
        deleteConfirming: false,
        showMoveSubmenu: false,
        sendTargets: [],
        showSendSubmenu: false,
        qrCodes: [URL_QR, WIFI_QR],
        showQrSaveSubmenu: true,
      },
    });

    const buttons = wrapper.findAll("button[role='menuitem']");
    const copyQrBtn = buttons.find((btn) => btn.text().includes("复制二维码链接") || btn.text().includes("Copy QR link"));
    const openQrBtn = buttons.find((btn) => btn.text().includes("打开二维码链接") || btn.text().includes("Open QR link"));
    const viewAllBtn = buttons.find((btn) => btn.text().includes("2"));

    expect(copyQrBtn).toBeDefined();
    expect(openQrBtn).toBeDefined();
    expect(viewAllBtn).toBeDefined();

    await copyQrBtn!.trigger("click");
    expect(wrapper.emitted("copy-qr")?.[0]).toEqual([URL_QR]);

    await openQrBtn!.trigger("click");
    expect(wrapper.emitted("open-qr-url")?.[0]).toEqual([URL_QR]);

    await viewAllBtn!.trigger("click");
    expect(wrapper.emitted("view-all-qr")).toHaveLength(1);

    const catBtn = buttons.find((btn) => btn.text().trim() === "APK");
    expect(catBtn).toBeDefined();
    await catBtn!.trigger("click");
    expect(wrapper.emitted("save-qr-to-category")?.[0]).toEqual(["cat-1", URL_QR]);

    wrapper.unmount();
  });

  it("纯 Wi-Fi 二维码不展示打开链接，展示复制内容与复制密码", async () => {
    const wrapper = mount(ClipContextMenu, {
      props: {
        contextMenu: { item: IMAGE_ITEM, index: 0, x: 50, y: 50 },
        categories: [],
        deleteLabel: "删除",
        deleteConfirming: false,
        showMoveSubmenu: false,
        sendTargets: [],
        showSendSubmenu: false,
        qrCodes: [WIFI_QR],
        showQrSaveSubmenu: false,
      },
    });

    const buttons = wrapper.findAll("button[role='menuitem']");
    const openQrBtn = buttons.find((btn) => btn.text().includes("打开二维码链接") || btn.text().includes("Open QR link"));
    const copyPwdBtn = buttons.find((btn) => btn.text().includes("复制密码") || btn.text().includes("Copy password"));

    expect(openQrBtn).toBeUndefined();
    expect(copyPwdBtn).toBeDefined();

    await copyPwdBtn!.trigger("click");
    expect(wrapper.emitted("copy-qr-password")?.[0]).toEqual([WIFI_QR]);
    wrapper.unmount();
  });
});
