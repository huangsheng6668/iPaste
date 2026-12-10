import { onMounted, onUnmounted, ref, type ComputedRef, type Ref } from "vue";
import { t } from "../i18n";
import { clipViewerStorageKey, ipasteApi } from "../lib/ipasteApi";
import { parseClipViewerHandoff } from "../lib/clipViewerHandoff";
import { errorMessage } from "../lib/appError";
import { isTauri } from "../lib/env";
import { readStored, removeStored } from "../platform/storage";
import { windowHandle } from "../platform/window";
import { useWindowDrag } from "./useWindowDrag";
import type { ClipViewerPayload, ClipViewItem } from "../types";

type EditorBridge = {
  hasChanged: ComputedRef<boolean>;
  applyChanges: () => Promise<void>;
  hideSelectionAction: () => void;
  draftText: Ref<string>;
};

type ViewerWindowOptions = {
  error: Ref<string | null>;
  /** 编辑器初始草稿来自 payload，读取在 loadPayload 中完成 */
  payload: Ref<ClipViewerPayload | null>;
  isImage: ComputedRef<boolean>;
  /** 主面板「识别文字」一键入口：payload 带 auto-recognize 时触发 */
  autoRecognize: () => void | Promise<void>;
};

export function useViewerWindow(editor: EditorBridge, options: ViewerWindowOptions) {
  const windowLabel = ref("");
  const isPinned = ref(isTauri);
  const showClosePrompt = ref(false);
  const isSavingBeforeClose = ref(false);
  let isForceClosing = false;
  let unlistenCloseRequested: (() => void) | null = null;

  // 无边框窗口标题区左键拖动（简单变体，与其它辅助窗口共用）
  const { startWindowDrag } = useWindowDrag();

  async function togglePinned() {
    isPinned.value = !isPinned.value;
    if (isTauri) {
      await windowHandle().setAlwaysOnTop(isPinned.value);
    }
  }

  async function closeWindow() {
    if (editor.hasChanged.value) {
      requestClose();
      return;
    }

    await forceCloseWindow();
  }

  function requestClose() {
    showClosePrompt.value = true;
    editor.hideSelectionAction();
  }

  function cancelClose() {
    showClosePrompt.value = false;
  }

  async function forceCloseWindow() {
    isForceClosing = true;
    const label = windowLabel.value || (isTauri ? windowHandle().label : "");
    // 交接条目随窗口销毁一并清理：否则每个打开过的条目都会永久留在
    // localStorage（旧实现里整份 item 也写进去），配额耗尽后查看器直接失效。
    if (label) removeStored(clipViewerStorageKey(label));
    if (isTauri) {
      try {
        await ipasteApi.closeClipViewer(label);
      } catch (unknownError) {
        isForceClosing = false;
        options.error.value = errorMessage(unknownError);
      }
      return;
    }

    window.close();
  }

  async function saveAndClose() {
    if (!editor.hasChanged.value) {
      await forceCloseWindow();
      return;
    }

    isSavingBeforeClose.value = true;
    try {
      await editor.applyChanges();
    } finally {
      isSavingBeforeClose.value = false;
    }

    if (!editor.hasChanged.value) {
      showClosePrompt.value = false;
      await forceCloseWindow();
    }
  }

  async function discardAndClose() {
    showClosePrompt.value = false;
    await forceCloseWindow();
  }

  async function loadPayload() {
    const params = new URLSearchParams(window.location.search);
    const label = params.get("label");
    if (!label) {
      options.error.value = t("viewer.payloadMissing");
      return;
    }
    windowLabel.value = label;

    const handoff = parseClipViewerHandoff(readStored(clipViewerStorageKey(label)));
    if (!handoff) {
      options.error.value = t("viewer.payloadExpired");
      return;
    }

    // Tauri 下交接只带 id：全文按 id 从后端取（大文本不走 localStorage）。
    // 旧版本遗留或浏览器 dev 的交接内嵌 item，直接使用。
    let item: ClipViewItem | undefined = handoff.item;
    if (!item && isTauri) {
      try {
        const fetched = await ipasteApi.getClipItem(handoff.itemId, handoff.collection);
        if (fetched) {
          item = { ...fetched, collection: handoff.collection } as ClipViewItem;
        }
      } catch {
        // 条目可能在窗口打开后被删除：落到下方统一的「载荷已过期」提示
      }
    }
    if (!item) {
      options.error.value = t("viewer.payloadExpired");
      return;
    }

    const next: ClipViewerPayload = {
      label: handoff.label,
      originalClipId: handoff.originalClipId,
      item,
    };
    options.payload.value = next;
    editor.draftText.value = item.text;

    // 主面板「识别文字」一键入口：打开即自动识别
    if (params.get("auto-recognize") === "1" && options.isImage.value) {
      void options.autoRecognize();
    }
  }

  function handleBeforeUnload(event: BeforeUnloadEvent) {
    if (isForceClosing || !editor.hasChanged.value) return;

    event.preventDefault();
    event.returnValue = "";
  }

  onMounted(async () => {
    if (isTauri) {
      try {
        isPinned.value = await windowHandle().isAlwaysOnTop();
      } catch {
        isPinned.value = true;
      }
    }
    window.addEventListener("beforeunload", handleBeforeUnload);
    if (isTauri) {
      unlistenCloseRequested = await windowHandle().onCloseRequested(async (event) => {
        event.preventDefault();
        if (isForceClosing) return;
        if (!editor.hasChanged.value) {
          await forceCloseWindow();
          return;
        }

        requestClose();
      });
    }
  });

  onUnmounted(() => {
    window.removeEventListener("beforeunload", handleBeforeUnload);
    unlistenCloseRequested?.();
    unlistenCloseRequested = null;
  });

  return {
    windowLabel,
    isPinned,
    showClosePrompt,
    isSavingBeforeClose,
    startWindowDrag,
    togglePinned,
    closeWindow,
    requestClose,
    cancelClose,
    forceCloseWindow,
    saveAndClose,
    discardAndClose,
    loadPayload,
    handleBeforeUnload,
  };
}
