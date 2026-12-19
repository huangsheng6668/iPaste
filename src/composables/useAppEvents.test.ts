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

it("useAppEvents 不再订阅任何动作（automation）事件", async () => {
  setActivePinia(createPinia());
  await useAppEvents(useIpasteStore());

  const subscribed = [...handlers.keys()];
  // 动作事件的三个常量（automationRunStarted/Output/Finished）已随功能从
  // IPASTE_EVENTS 删除，无法再按常量名引用；这里按事件值兜底——旧事件名都含
  // "automation"，任何以别名重新订阅的动作事件同样会被这条正则拦下。
  expect(subscribed.filter((event) => /automation/i.test(event))).toEqual([]);
  // 既有非动作事件仍在订阅（证明上面的「空」不是因为整体没订阅而空洞通过）
  expect(subscribed).toContain(IPASTE_EVENTS.clipboardCaptured);
  expect(subscribed).toContain(IPASTE_EVENTS.deviceContentChanged);
});
