import type { ImageQrResult } from "../../types";
import { isTauri } from "../env";
import { call, callStrict } from "./call";

const EMPTY_QR_RESULT: ImageQrResult = { codes: [], durationMs: 0 };

/** 二维码域：图片二维码识别与经后端强校验的外部链接打开。 */
export const qrcodeApi = {
  detectImageQrCodes(imagePath: string): Promise<ImageQrResult> {
    return call<ImageQrResult>("detect_image_qr_codes", { imagePath }, EMPTY_QR_RESULT);
  },
  async openQrUrl(url: string): Promise<void> {
    if (isTauri) {
      return callStrict<void>("open_qr_url", { url });
    }
    // 浏览器 dev 模式同样只放行 http/https，避免开发回落绕过安全限制
    let parsed: URL;
    try {
      parsed = new URL(url.trim());
    } catch {
      throw new Error("Invalid URL");
    }
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
      throw new Error(`Unsupported URL scheme: ${parsed.protocol}`);
    }
    window.open(parsed.toString(), "_blank", "noopener,noreferrer");
  },
};
