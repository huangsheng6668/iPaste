import { describe, it, expect } from "vitest";
import {
  buildClipQrSummary,
  buildQrCategoryDisplayName,
  extractNonWebScheme,
  formatQrBadgeTooltip,
  formatQrShortLabel,
  getPrimaryQrCode,
  isOpenableQrCode,
  qrKindI18nKey,
  qrWarningI18nKey,
} from "./qrDisplay";
import type { QrCodeItem } from "../../types";

function makeUrlCode(overrides: Partial<QrCodeItem> = {}): QrCodeItem {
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
    ...overrides,
  };
}

function makeTextCode(rawText: string): QrCodeItem {
  return {
    rawText,
    kind: "text",
    urlInfo: null,
    wifiInfo: null,
    bounds: null,
  };
}

function makeWifiCode(ssid: string): QrCodeItem {
  return {
    rawText: `WIFI:T:WPA;S:${ssid};P:secret;;`,
    kind: "wifi",
    urlInfo: null,
    wifiInfo: { ssid, security: "WPA", password: "secret" },
    bounds: null,
  };
}

describe("qrDisplay", () => {
  it("identifies openable url codes only", () => {
    expect(isOpenableQrCode(makeUrlCode())).toBe(true);
    expect(isOpenableQrCode(makeUrlCode({ urlInfo: null }))).toBe(false);
    expect(isOpenableQrCode(makeTextCode("hello"))).toBe(false);
    expect(
      isOpenableQrCode({
        rawText: "intent://scan",
        kind: "otherScheme",
        urlInfo: null,
        wifiInfo: null,
        bounds: null,
      }),
    ).toBe(false);
  });

  it("picks the first url as primary code, falling back to the first item", () => {
    const text = makeTextCode("plain");
    const url = makeUrlCode();
    expect(getPrimaryQrCode([])).toBeNull();
    expect(getPrimaryQrCode([text])).toEqual(text);
    expect(getPrimaryQrCode([text, url])).toEqual(url);
  });

  it("formats short labels for url, wifi, and truncated text", () => {
    expect(formatQrShortLabel(makeUrlCode())).toBe("cdn.example.com");
    expect(formatQrShortLabel(makeWifiCode("Office-5G"))).toBe("Office-5G");
    expect(formatQrShortLabel(makeTextCode("  line1\n  line2  "))).toBe("line1 line2");
    expect(formatQrShortLabel(makeTextCode("abcdefghij"), 6)).toBe("abcde…");
  });

  it("builds category display name and extracts non-web scheme", () => {
    expect(buildQrCategoryDisplayName(makeUrlCode())).toBe("cdn.example.com/app.apk");
    expect(buildQrCategoryDisplayName(makeWifiCode("Lab"))).toBe("Lab");
    expect(buildQrCategoryDisplayName(makeTextCode("note"))).toBeNull();

    expect(extractNonWebScheme("intent://scan/#Intent")).toBe("intent");
    expect(extractNonWebScheme("JavaScript:alert(1)")).toBe("javascript");
    expect(extractNonWebScheme("plain text")).toBeNull();
  });

  it("maps warning and kind keys to i18n keys", () => {
    expect(qrWarningI18nKey("executableDownload")).toBe("qr.warning.executableDownload");
    expect(qrWarningI18nKey("insecureHttp")).toBe("qr.warning.insecureHttp");
    expect(qrKindI18nKey("url")).toBe("qr.kind.url");
    expect(qrKindI18nKey("vCard")).toBe("qr.kind.vCard");
  });

  it("builds clip QR summary preferring first URL and formats badge tooltip", () => {
    expect(buildClipQrSummary("clip-1", [])).toBeNull();

    const text = makeTextCode("plain");
    const url = makeUrlCode();
    const mixed = buildClipQrSummary("clip-1", [text, url]);
    expect(mixed).toEqual({
      clipId: "clip-1",
      count: 2,
      primaryKind: "url",
      primaryText: url.rawText,
      primaryHost: "cdn.example.com",
    });
    expect(formatQrBadgeTooltip(mixed!, "检测到 2 个二维码")).toBe("检测到 2 个二维码 · cdn.example.com");

    const textOnly = buildClipQrSummary("clip-2", [text]);
    expect(textOnly).toEqual({
      clipId: "clip-2",
      count: 1,
      primaryKind: "text",
      primaryText: "plain",
      primaryHost: null,
    });
    expect(formatQrBadgeTooltip(textOnly!, "检测到 1 个二维码")).toBe("检测到 1 个二维码");
  });
});
