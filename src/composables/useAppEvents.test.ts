import { createPinia, setActivePinia } from "pinia";
import { expect, it, vi } from "vitest";
import { useIpasteStore } from "../stores/ipasteStore";
import { useUiStore } from "../stores/uiStore";
import { IPASTE_EVENTS } from "../types/generated/events";
import { useAppEvents } from "./useAppEvents";

const { handlers } = vi.hoisted(() => ({ handlers: new Map<string, (payload: unknown) => void>() }));
vi.mock("../lib/env", () => ({ isTauri: true }));
vi.mock("../platform/events", () => ({
  subscribe: async (event: string, handler: (payload: unknown) => void) => {
    handlers.set(event, handler);
    return () => handlers.delete(event);
  },
}));

it("refreshes silently during append-copy and keeps changes during an in-flight reload", async () => {
  vi.useFakeTimers();
  try {
    setActivePinia(createPinia());
    const store = useIpasteStore();
    const toast = vi.spyOn(useUiStore(), "pushToast");
    let finishFirst!: () => void;
    const load = vi.spyOn(store, "load").mockResolvedValue(undefined)
      .mockReturnValueOnce(new Promise((resolve) => { finishFirst = resolve; }));
    await useAppEvents(store);
    const receiveSilently = () => handlers.get(IPASTE_EVENTS.deviceContentChanged)?.(null);

    receiveSilently();
    receiveSilently();
    await vi.advanceTimersByTimeAsync(250);
    expect(load).toHaveBeenCalledTimes(1);

    handlers.get(IPASTE_EVENTS.appendCopyChanged)?.({ isEnabled: true });
    expect(store.isAppendCopyEnabled).toBe(true);
    receiveSilently();
    await vi.advanceTimersByTimeAsync(300);
    expect(load).toHaveBeenCalledTimes(1);
    finishFirst();
    await vi.advanceTimersByTimeAsync(250);
    expect(load).toHaveBeenCalledTimes(2);
    expect(toast).not.toHaveBeenCalled();
  } finally {
    vi.useRealTimers();
  }
});

it("records clipQrDetected summaries even while the main panel is hidden", async () => {
  setActivePinia(createPinia());
  const store = useIpasteStore();
  vi.spyOn(store, "load").mockResolvedValue(undefined);
  await useAppEvents(store);

  handlers.get(IPASTE_EVENTS.panelVisibilityChanged)?.({ visible: false });
  handlers.get(IPASTE_EVENTS.clipQrDetected)?.({
    clipId: "img-42",
    count: 1,
    primaryKind: "url",
    primaryText: "https://dl.example.com/app.apk",
    primaryHost: "dl.example.com",
  });

  expect(store.qrSummaryByClipId["img-42"]).toEqual({
    clipId: "img-42",
    count: 1,
    primaryKind: "url",
    primaryText: "https://dl.example.com/app.apk",
    primaryHost: "dl.example.com",
  });
});
