import { computed, onScopeDispose, ref } from "vue";
import { t } from "../i18n";
import { ipasteApi } from "../lib/ipasteApi";
import { useCategoryStore } from "../stores/categoryStore";
import { showError, useUiStore } from "../stores/uiStore";
import {
  buildQrCategoryDisplayName,
  getPrimaryQrCode,
  isOpenableQrCode,
} from "../stores/lib/qrDisplay";
import type { QrCodeItem } from "../types";

const COPIED_FEEDBACK_MS = 1600;

/**
 * 图片二维码识别与动作流（供图片查看器 ClipViewerWindow 与截图 OCR 结果窗 OcrResultWindow 共用）。
 * 所有链接打开前一律进入确认弹窗状态，不区分高低风险跳过确认。
 */
export function useImageQr() {
  const categoryStore = useCategoryStore();
  const uiStore = useUiStore();

  const qrCodes = ref<QrCodeItem[]>([]);
  const isScanningQr = ref(false);
  const pendingOpenCode = ref<QrCodeItem | null>(null);
  const copiedKey = ref<string | null>(null);
  const isSavingToCategory = ref(false);

  let scanSeq = 0;
  let copiedTimer: number | null = null;

  const primaryQrCode = computed<QrCodeItem | null>(() => getPrimaryQrCode(qrCodes.value));
  const hasQrCodes = computed<boolean>(() => qrCodes.value.length > 0);

  function clearCopiedTimer() {
    if (copiedTimer !== null) {
      window.clearTimeout(copiedTimer);
      copiedTimer = null;
    }
  }

  function markCopied(key: string) {
    clearCopiedTimer();
    copiedKey.value = key;
    copiedTimer = window.setTimeout(() => {
      copiedKey.value = null;
      copiedTimer = null;
    }, COPIED_FEEDBACK_MS);
  }

  function isCopied(key: string): boolean {
    return copiedKey.value === key;
  }

  function resetQr() {
    scanSeq += 1;
    qrCodes.value = [];
    isScanningQr.value = false;
    pendingOpenCode.value = null;
  }

  async function scanQr(imagePath: string): Promise<QrCodeItem[]> {
    const trimmed = imagePath.trim();
    if (!trimmed) {
      resetQr();
      return [];
    }

    const seq = ++scanSeq;
    isScanningQr.value = true;
    try {
      const result = await ipasteApi.detectImageQrCodes(trimmed);
      if (seq !== scanSeq) return [];
      qrCodes.value = result.codes;
      return result.codes;
    } catch {
      // 自动静默扫描失败不弹 toast 干扰用户，按无二维码处理
      if (seq === scanSeq) {
        qrCodes.value = [];
      }
      return [];
    } finally {
      if (seq === scanSeq) {
        isScanningQr.value = false;
      }
    }
  }

  async function copyQrCode(code: QrCodeItem): Promise<void> {
    try {
      const clipType = code.kind === "url" ? "link" : "text";
      await ipasteApi.copyClip(clipType, code.rawText);
      markCopied(code.rawText);
    } catch (unknownError) {
      showError(unknownError);
    }
  }

  async function copyWifiPassword(code: QrCodeItem): Promise<void> {
    const password = code.wifiInfo?.password;
    if (!password) return;
    try {
      await ipasteApi.copyClip("text", password);
      markCopied(`wifi-password:${code.rawText}`);
    } catch (unknownError) {
      showError(unknownError);
    }
  }

  function requestOpenQrUrl(code: QrCodeItem): void {
    if (!isOpenableQrCode(code)) return;
    pendingOpenCode.value = code;
  }

  function cancelOpenQrUrl(): void {
    pendingOpenCode.value = null;
  }

  async function confirmOpenQrUrl(): Promise<void> {
    const target = pendingOpenCode.value;
    if (!target || !target.urlInfo) return;
    pendingOpenCode.value = null;
    try {
      await ipasteApi.openQrUrl(target.urlInfo.normalizedUrl);
    } catch (unknownError) {
      showError(unknownError);
    }
  }

  async function saveQrCodeToCategory(categoryId: string, code: QrCodeItem): Promise<boolean> {
    if (isSavingToCategory.value) return false;
    isSavingToCategory.value = true;
    try {
      const displayName = buildQrCategoryDisplayName(code);
      await categoryStore.addTextToCategory(categoryId, code.rawText, displayName);
      const categoryName =
        categoryStore.categories.find((category) => category.id === categoryId)?.name ?? "";
      uiStore.pushToast(t("qr.savedToCategoryToast", { name: categoryName }));
      return true;
    } catch (unknownError) {
      showError(unknownError);
      return false;
    } finally {
      isSavingToCategory.value = false;
    }
  }

  async function createCategoryWithQrCode(name: string, code: QrCodeItem): Promise<boolean> {
    if (isSavingToCategory.value) return false;
    isSavingToCategory.value = true;
    try {
      const displayName = buildQrCategoryDisplayName(code);
      const { category } = await categoryStore.createCategoryWithText(name, code.rawText, displayName);
      uiStore.pushToast(t("qr.savedToCategoryToast", { name: category.name }));
      return true;
    } catch (unknownError) {
      showError(unknownError);
      return false;
    } finally {
      isSavingToCategory.value = false;
    }
  }

  onScopeDispose(() => {
    clearCopiedTimer();
  });

  return {
    qrCodes,
    primaryQrCode,
    hasQrCodes,
    isScanningQr,
    pendingOpenCode,
    copiedKey,
    isSavingToCategory,
    isCopied,
    resetQr,
    scanQr,
    copyQrCode,
    copyWifiPassword,
    requestOpenQrUrl,
    cancelOpenQrUrl,
    confirmOpenQrUrl,
    saveQrCodeToCategory,
    createCategoryWithQrCode,
  };
}
