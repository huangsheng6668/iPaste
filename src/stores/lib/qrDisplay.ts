import type { I18nKey } from "../../i18n";
import type { ClipQrDetected, QrCodeItem, QrPayloadKind, QrSecurityWarning } from "../../types";

const DEFAULT_SHORT_LABEL_MAX_LEN = 48;
const CATEGORY_DISPLAY_NAME_MAX_LEN = 60;

/** 仅 http/https 链接允许在浏览器中直接打开。 */
export function isOpenableQrCode(code: QrCodeItem): boolean {
  return code.kind === "url" && code.urlInfo !== null;
}

/** 操作条主推条目：优先第一条可打开的 URL，否则取第一条（后端已按位置排好序）。 */
export function getPrimaryQrCode(codes: readonly QrCodeItem[]): QrCodeItem | null {
  const firstUrl = codes.find(isOpenableQrCode);
  return firstUrl ?? codes[0] ?? null;
}

/** 生成面向紧凑操作条/列表的单行短标签：URL 显示 host，Wi-Fi 显示 SSID，其余折叠空白截断。 */
export function formatQrShortLabel(code: QrCodeItem, maxLen: number = DEFAULT_SHORT_LABEL_MAX_LEN): string {
  if (code.kind === "url" && code.urlInfo) {
    return code.urlInfo.host;
  }
  if (code.kind === "wifi" && code.wifiInfo) {
    return code.wifiInfo.ssid;
  }
  const collapsed = code.rawText.replace(/\s+/g, " ").trim();
  if (collapsed.length <= maxLen) return collapsed;
  return `${collapsed.slice(0, Math.max(1, maxLen - 1))}…`;
}

/** 收藏二维码内容到分类时的默认显示名（URL 取 host/文件名，Wi-Fi 取 SSID，其余留空走 previewText）。 */
export function buildQrCategoryDisplayName(code: QrCodeItem): string | null {
  if (code.kind === "url" && code.urlInfo) {
    const label = code.urlInfo.fileName
      ? `${code.urlInfo.host}/${code.urlInfo.fileName}`
      : code.urlInfo.host;
    return label.length <= CATEGORY_DISPLAY_NAME_MAX_LEN
      ? label
      : `${label.slice(0, CATEGORY_DISPLAY_NAME_MAX_LEN - 1)}…`;
  }
  if (code.kind === "wifi" && code.wifiInfo && code.wifiInfo.ssid.trim()) {
    return code.wifiInfo.ssid.trim();
  }
  return null;
}

/** 从非网页协议原文中提取 scheme 名称，用于提示文案。 */
export function extractNonWebScheme(rawText: string): string | null {
  const match = /^([a-zA-Z][a-zA-Z0-9+.-]*):/.exec(rawText.trim());
  return match ? match[1].toLowerCase() : null;
}

const WARNING_I18N_KEYS: Record<QrSecurityWarning, I18nKey> = {
  insecureHttp: "qr.warning.insecureHttp",
  executableDownload: "qr.warning.executableDownload",
  ipHost: "qr.warning.ipHost",
  punycodeHost: "qr.warning.punycodeHost",
  userInfoInUrl: "qr.warning.userInfoInUrl",
  shortenerDomain: "qr.warning.shortenerDomain",
  nonStandardPort: "qr.warning.nonStandardPort",
};

export function qrWarningI18nKey(warning: QrSecurityWarning): I18nKey {
  return WARNING_I18N_KEYS[warning];
}

const KIND_I18N_KEYS: Record<QrPayloadKind, I18nKey> = {
  url: "qr.kind.url",
  otherScheme: "qr.kind.otherScheme",
  wifi: "qr.kind.wifi",
  vCard: "qr.kind.vCard",
  text: "qr.kind.text",
};

export function qrKindI18nKey(kind: QrPayloadKind): I18nKey {
  return KIND_I18N_KEYS[kind];
}

/**
 * 将完整的二维码识别结果折算为卡片角标所需的轻量摘要，与 Rust 侧
 * `build_qr_detected_payload` 口径一致：主推条目优先第一条 URL，其次第一条。
 */
export function buildClipQrSummary(
  clipId: string,
  codes: readonly QrCodeItem[],
): ClipQrDetected | null {
  const primary = getPrimaryQrCode(codes);
  if (!primary) return null;
  return {
    clipId,
    count: codes.length,
    primaryKind: primary.kind,
    primaryText: primary.rawText,
    primaryHost: primary.urlInfo?.host ?? null,
  };
}

/** 构造卡片二维码角标的提示文案：存在域名时附加主域名，否则仅展示检出数量。 */
export function formatQrBadgeTooltip(
  summary: ClipQrDetected,
  baseLabel: string,
): string {
  const host = summary.primaryHost?.trim();
  return host ? `${baseLabel} · ${host}` : baseLabel;
}
