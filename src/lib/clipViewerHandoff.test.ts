import { describe, it, expect } from "vitest";
import { parseClipViewerHandoff } from "./clipViewerHandoff";
import type { ClipViewItem } from "../types";

const categoryItem = {
  id: "category-item-1",
  collection: "category" as const,
  clipType: "text" as const,
  contentHash: "hash-1",
  displayName: null,
  previewText: "preview",
  text: "full text",
  categoryId: "cat-1",
  clipSnapshotId: "clip-1",
  sortOrder: 0,
  createdAt: "2026-01-01T00:00:00Z",
  updatedAt: "2026-01-01T00:00:00Z",
  syncState: "local" as const,
  isPinned: false,
} satisfies ClipViewItem;

describe("parseClipViewerHandoff", () => {
  it("parses the id-only handoff written in Tauri mode", () => {
    const handoff = parseClipViewerHandoff(
      JSON.stringify({
        label: "clip-viewer-1",
        itemId: "category-item-1",
        originalClipId: "clip-1",
        collection: "category",
      }),
    );

    expect(handoff).toEqual({
      label: "clip-viewer-1",
      itemId: "category-item-1",
      originalClipId: "clip-1",
      collection: "category",
      item: undefined,
    });
  });

  it("derives itemId and collection from a legacy payload that embeds the item", () => {
    const handoff = parseClipViewerHandoff(
      JSON.stringify({
        label: "clip-viewer-2",
        originalClipId: "clip-1",
        item: categoryItem,
      }),
    );

    expect(handoff?.itemId).toBe("category-item-1");
    expect(handoff?.collection).toBe("category");
    expect(handoff?.item).toEqual(categoryItem);
  });

  it("keeps the embedded item only when it matches the handoff collection", () => {
    const handoff = parseClipViewerHandoff(
      JSON.stringify({
        label: "clip-viewer-3",
        itemId: "category-item-1",
        originalClipId: "clip-1",
        collection: "history",
        item: categoryItem,
      }),
    );

    expect(handoff?.item).toBeUndefined();
    expect(handoff?.collection).toBe("history");
  });

  it("rejects malformed payloads", () => {
    expect(parseClipViewerHandoff(null)).toBeNull();
    expect(parseClipViewerHandoff("not json")).toBeNull();
    expect(parseClipViewerHandoff(JSON.stringify({}))).toBeNull();
    expect(
      parseClipViewerHandoff(
        JSON.stringify({ label: "l", itemId: "id", originalClipId: "c", collection: "unknown" }),
      ),
    ).toBeNull();
    expect(
      parseClipViewerHandoff(
        JSON.stringify({ label: "l", itemId: "", originalClipId: "c", collection: "history" }),
      ),
    ).toBeNull();
  });
});
