import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { flushPromises } from "@vue/test-utils";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { effectScope, ref } from "vue";
import { useSyncPilot } from "./pilot";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

let scope: ReturnType<typeof effectScope>;
beforeEach(() => {
  vi.resetAllMocks();
  scope = effectScope();
});
afterEach(() => scope.stop());

it("keeps a live change over a late preference read and retires the listener off desktop", async () => {
  const desktop = ref(false);
  const stop = vi.fn();
  let change!: (enabled: boolean) => void;
  vi.mocked(listen).mockImplementation(async (event, handler) => {
    change = (payload) => handler({ event, payload, id: 1 });
    return stop;
  });
  let resolve!: (value: boolean) => void;
  vi.mocked(invoke).mockReturnValueOnce(
    new Promise<boolean>((done) => {
      resolve = done;
    }),
  );
  const pilot = scope.run(() => useSyncPilot(() => desktop.value))!;
  expect(listen).not.toHaveBeenCalled();
  desktop.value = true;
  await flushPromises();
  expect(listen).toHaveBeenCalledWith(
    "sync-pilot-preference-changed",
    expect.any(Function),
  );
  expect(invoke).toHaveBeenCalledWith("sync_pilot_preference");
  change(true);
  resolve(false);
  await flushPromises();
  expect(pilot.enabled.value).toBe(true);
  desktop.value = false;
  await flushPromises();
  expect(stop).toHaveBeenCalledOnce();
  change(true);
  expect(pilot.available.value).toBe(false);
  expect(pilot.enabled.value).toBe(false);
});

it("reads even without notifications and accepts only confirmed preference writes", async () => {
  vi.mocked(listen).mockRejectedValueOnce(new Error());
  vi.mocked(invoke)
    .mockResolvedValueOnce(false)
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce(true);
  const pilot = scope.run(() => useSyncPilot(() => true))!;
  await flushPromises();
  expect(pilot.available.value).toBe(true);
  await expect(pilot.setEnabled(true)).rejects.toThrow();
  expect(pilot.enabled.value).toBe(false);
  await pilot.setEnabled(true);
  expect(invoke).toHaveBeenLastCalledWith("sync_pilot_preference", {
    enabled: true,
  });
  expect(pilot.enabled.value).toBe(true);
});

it("ignores notifications when the native build has no sync pilot", async () => {
  let change!: () => void;
  vi.mocked(listen).mockImplementation(async (event, handler) => {
    change = () => handler({ event, payload: true, id: 1 });
    change();
    return vi.fn<() => void>();
  });
  vi.mocked(invoke).mockResolvedValueOnce(null);
  const pilot = scope.run(() => useSyncPilot(() => true))!;
  await flushPromises();
  expect(pilot.available.value).toBe(false);
  change();
  expect(pilot.enabled.value).toBe(false);
  expect(pilot.available.value).toBe(false);
});

it("keeps the pilot unavailable when the preference cannot be read", async () => {
  vi.mocked(listen).mockResolvedValueOnce(vi.fn());
  vi.mocked(invoke).mockRejectedValueOnce(new Error());
  const pilot = scope.run(() => useSyncPilot(() => true))!;
  await flushPromises();
  expect(invoke).toHaveBeenCalledOnce();
  expect(pilot.available.value).toBe(false);
});
