import type { ClipViewerHandoff, ClipViewItem } from "../types";

function isClipViewItem(value: unknown): value is ClipViewItem {
  if (!value || typeof value !== "object") return false;
  const item = value as Record<string, unknown>;
  return (
    typeof item.id === "string" &&
    (item.collection === "history" || item.collection === "category")
  );
}

/**
 * 解析查看器窗口的 localStorage 交接载荷。
 *
 * 新格式（Tauri）只带 itemId/collection，全文由 `get_clip_item` 命令取；
 * 旧版本遗留的 `{label, originalClipId, item}`（以及浏览器 dev 的交接）
 * 仍内嵌完整 item——itemId/collection 从它派生，兼容升级瞬间已打开的窗口。
 * 非法内容一律返回 null，由调用方展示「载荷已过期」。
 */
export function parseClipViewerHandoff(raw: string | null): ClipViewerHandoff | null {
  if (!raw) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return null;
  }
  if (!parsed || typeof parsed !== "object") return null;
  const record = parsed as Record<string, unknown>;

  const label = typeof record.label === "string" ? record.label : "";
  const originalClipId =
    typeof record.originalClipId === "string" ? record.originalClipId : "";
  if (!label || !originalClipId) return null;

  const embedded = isClipViewItem(record.item) ? record.item : undefined;
  const collection =
    record.collection === "history" || record.collection === "category"
      ? record.collection
      : embedded?.collection;
  if (!collection) return null;

  const itemId =
    typeof record.itemId === "string" && record.itemId
      ? record.itemId
      : embedded?.id;
  if (!itemId) return null;

  return {
    label,
    itemId,
    originalClipId,
    collection,
    item: embedded?.collection === collection ? embedded : undefined,
  };
}
