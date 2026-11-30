import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { SituateLoading } from "@situate/ui";
import ActivityView from "./ActivityView.vue";
import { scheduleEvents } from "./model";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

const empty = { currentDevice: "local", devices: [], schedules: [] };
const stopListening = vi.fn();

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

enableAutoUnmount(afterEach);
beforeEach(() => {
  stopListening.mockClear();
  vi.mocked(invoke).mockReset().mockResolvedValue(empty);
  vi.mocked(listen).mockReset().mockResolvedValue(stopListening);
});
afterEach(() => vi.useRealTimers());

it("reads schedules once after subscribing without showing a loader for a fast result", async () => {
  vi.useFakeTimers();
  const subscription = deferred<() => void>();
  vi.mocked(listen).mockReturnValueOnce(subscription.promise);
  const wrapper = mount(ActivityView, { props: { workspaceId: "garden" } });
  const heading = wrapper.get("h1").element;
  const calendar = wrapper.get("header img").element;
  await flushPromises();
  expect(invoke).not.toHaveBeenCalled();
  expect(wrapper.text()).not.toContain("⟦scheduling.empty⟧");

  subscription.resolve(stopListening);
  await flushPromises();
  await vi.advanceTimersByTimeAsync(200);
  expect(invoke).toHaveBeenCalledExactlyOnceWith("plugin_schedules", {
    scope: "garden",
    request: { operation: "list" },
  });
  expect(wrapper.findComponent(SituateLoading).exists()).toBe(false);
  expect(wrapper.text()).toContain("⟦scheduling.empty⟧");
  expect(wrapper.get("h1").element).toBe(heading);
  expect(wrapper.get("header img").element).toBe(calendar);
});

it("shows a slow initial read inline but keeps the result visible during refresh", async () => {
  vi.useFakeTimers();
  const result = deferred<typeof empty>();
  vi.mocked(invoke).mockReturnValueOnce(result.promise);
  const wrapper = mount(ActivityView, { props: { workspaceId: "garden" } });
  await vi.advanceTimersByTimeAsync(199);
  const loading = wrapper.getComponent(SituateLoading);
  expect(loading.props("placement")).toBe("inline");
  const results = wrapper.get('[aria-busy="true"]');
  expect(results.element.contains(loading.element)).toBe(false);
  expect(loading.text()).toBe("");
  await vi.advanceTimersByTimeAsync(1);
  expect(loading.text()).toBe("⟦scheduling.loading⟧");

  result.resolve(empty);
  await flushPromises();
  expect(results.attributes("aria-busy")).toBe("false");
  expect(wrapper.findComponent(SituateLoading).exists()).toBe(false);
  expect(wrapper.text()).toContain("⟦scheduling.empty⟧");

  const refresh = deferred<typeof empty>();
  vi.mocked(invoke).mockReturnValueOnce(refresh.promise);
  const onChange = vi.mocked(listen).mock.calls[0]![1];
  onChange({ event: scheduleEvents, id: 1, payload: "garden" });
  await vi.advanceTimersByTimeAsync(250);
  expect(invoke).toHaveBeenCalledTimes(2);
  expect(wrapper.findComponent(SituateLoading).exists()).toBe(false);
  expect(wrapper.text()).toContain("⟦scheduling.empty⟧");
  refresh.resolve(empty);
  await flushPromises();
});

it("can still read schedules when subscribing fails", async () => {
  vi.mocked(listen).mockRejectedValueOnce(new Error("Could not subscribe"));
  const wrapper = mount(ActivityView, { props: { workspaceId: "garden" } });
  await flushPromises();
  expect(invoke).toHaveBeenCalledTimes(1);
  expect(wrapper.text()).toContain("⟦scheduling.empty⟧");
});
