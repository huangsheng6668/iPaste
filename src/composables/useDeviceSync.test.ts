import { flushPromises, mount } from "@vue/test-utils";
import { defineComponent } from "vue";
import { expect, it, vi } from "vitest";
import { ipasteApi } from "../lib/ipasteApi";
import { IPASTE_EVENTS } from "../types/generated/events";
import type { PairRequested } from "../types/generated/PairRequested";
import { useDeviceSync } from "./useDeviceSync";

const { handlers } = vi.hoisted(() => ({ handlers: new Map<string, (payload: unknown) => void>() }));
vi.mock("../lib/env", () => ({ isTauri: true }));
vi.mock("../platform/events", () => ({
  subscribe: async (event: string, handler: (payload: unknown) => void) => {
    handlers.set(event, handler);
    return () => handlers.delete(event);
  },
}));
vi.mock("../lib/ipasteApi", () => ({
  ipasteApi: {
    deviceList: vi.fn().mockResolvedValue([]),
    nearbyDevices: vi.fn().mockResolvedValue([]),
    pairingPending: vi.fn(),
    pairingRespond: vi.fn().mockResolvedValue(undefined),
  },
}));

it("removes an expired dialog without letting its ID approve a newer request", async () => {
  const expired = { requestId: "old", deviceName: "Peer", fingerprint: "abcdef01" };
  const current = { ...expired, requestId: "new" };
  const fetchPending = vi.mocked(ipasteApi.pairingPending);
  fetchPending.mockResolvedValue(expired);
  let sync!: ReturnType<typeof useDeviceSync>;
  const wrapper = mount(defineComponent({
    setup() {
      sync = useDeviceSync();
      return () => sync.pairRequest.value?.requestId ?? "";
    },
  }));
  await flushPromises();
  expect(wrapper.text()).toBe("old");

  // A snapshot taken before resolution can arrive after the resolution event.
  let resolveOld!: (request: PairRequested) => void;
  fetchPending.mockReturnValueOnce(new Promise((resolve) => { resolveOld = resolve; }));
  handlers.get(IPASTE_EVENTS.pairRequest)?.(expired);
  fetchPending.mockResolvedValue(null);
  handlers.get(IPASTE_EVENTS.pairResolved)?.({ requestId: expired.requestId });
  resolveOld(expired);
  await flushPromises();
  expect(wrapper.text()).toBe("");

  fetchPending.mockResolvedValue(current);
  handlers.get(IPASTE_EVENTS.pairRequest)?.(current);
  await flushPromises();
  handlers.get(IPASTE_EVENTS.pairResolved)?.({ requestId: expired.requestId });
  sync.respondPair(expired.requestId, true);
  await flushPromises();
  expect(wrapper.text()).toBe("new");
  expect(ipasteApi.pairingRespond).not.toHaveBeenCalled();
  sync.respondPair(current.requestId, true);
  expect(ipasteApi.pairingRespond).toHaveBeenCalledWith("new", true);
  wrapper.unmount();
});
