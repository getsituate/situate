import { invoke } from "@tauri-apps/api/core";
import { createApp, h, nextTick, ref } from "vue";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
  createIncidentHistory,
  useIncidentIndicator,
  type DiagnosticIncident,
} from "./incidents";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const native = vi.mocked(invoke);
const occurrence = (id: string, seen = false): DiagnosticIncident => ({
  id: "incident",
  latestOccurrenceId: id,
  latestOccurrenceSeen: seen,
  occurredAt: 200,
  firstOccurredAt: 100,
  count: 2,
  source: "conversation",
  code: "contention",
  appVersion: "1.0.0",
  events: [],
});
const snapshot = (
  indicatorEnabled: boolean,
  ...incidents: DiagnosticIncident[]
) => ({ indicatorEnabled, incidents, truncated: false });

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((complete) => {
    resolve = complete;
  });
  return { promise, resolve };
}

beforeEach(() => native.mockReset());
afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

test("only a new unreviewed occurrence raises a notice, even within an existing group", async () => {
  const old = occurrence("old");
  const reviewedElsewhere = occurrence("reviewed-elsewhere", true);
  const latest = occurrence("latest");
  native
    .mockResolvedValueOnce(snapshot(true, old))
    .mockResolvedValueOnce(snapshot(true, reviewedElsewhere))
    .mockResolvedValueOnce(snapshot(true, latest))
    .mockResolvedValueOnce(snapshot(true, latest))
    .mockResolvedValueOnce(undefined)
    .mockResolvedValueOnce(snapshot(true))
    .mockResolvedValueOnce(snapshot(false, old));

  const history = createIncidentHistory();
  await history.refresh();
  expect(history.indicator.value).toBeUndefined();
  await history.refresh();
  await history.markSeen(reviewedElsewhere);
  expect(history.indicator.value).toBeUndefined();
  await history.refresh();
  expect(history.indicator.value).toEqual(latest);
  await history.refresh();
  expect(history.indicator.value).toEqual(latest);
  await Promise.all([history.markSeen(latest), history.markSeen(latest)]);
  expect(history.indicator.value).toBeUndefined();
  expect(
    native.mock.calls.filter(([name]) => name.endsWith("mark_seen")),
  ).toEqual([["diagnostic_incidents_mark_seen", { occurrenceId: "latest" }]]);
  await history.refresh();
  await history.refresh();
  expect(history.state.snapshot?.incidents).toEqual([old]);
  expect(history.indicator.value).toBeUndefined();
});

test("loading shares a pending read and distinguishes a failure from an empty history", async () => {
  const first = deferred<ReturnType<typeof snapshot>>();
  native
    .mockReturnValueOnce(first.promise)
    .mockRejectedValueOnce(new Error("unavailable"))
    .mockResolvedValueOnce(snapshot(false));
  const history = createIncidentHistory();
  const pending = history.refresh();
  expect(history.refresh()).toBe(pending);
  const old = occurrence("old");
  first.resolve(snapshot(false, old));
  await pending;
  expect(native).toHaveBeenCalledTimes(1);
  await history.refresh();
  expect(history.state.unavailable).toBe(true);
  expect(history.state.snapshot?.incidents).toEqual([old]);
  await history.refresh();
  expect(history.state.unavailable).toBe(false);
  expect(history.state.snapshot?.incidents).toEqual([]);
});

test("the setting baselines retained incidents, preserves them when turned off and keeps the last confirmed value on failure", async () => {
  const baseline = occurrence("existing");
  const duringOptIn = occurrence("during-opt-in");
  const newest = occurrence("newest");
  const write = deferred<boolean>();
  native
    .mockResolvedValueOnce(snapshot(false, baseline))
    .mockReturnValueOnce(write.promise)
    .mockResolvedValueOnce(snapshot(true, duringOptIn))
    .mockResolvedValueOnce(snapshot(true, newest))
    .mockRejectedValueOnce(new Error("not saved"))
    .mockResolvedValueOnce(false);
  const history = createIncidentHistory();
  await history.refresh();
  const enabling = history.setIndicator(true);
  expect(history.state.saving).toBe(true);
  await Promise.all([history.setIndicator(false), history.refresh()]);
  expect(native).toHaveBeenCalledTimes(2);
  write.resolve(true);
  await enabling;
  expect(history.state.saving).toBe(false);
  expect(history.indicator.value).toBeUndefined();
  await history.refresh();
  expect(history.indicator.value).toEqual(newest);
  await expect(history.setIndicator(false)).rejects.toThrow("not saved");
  expect(history.state.saving).toBe(false);
  expect(history.indicator.value).toEqual(newest);
  await history.setIndicator(false);
  expect(history.state.snapshot).toEqual(snapshot(false, newest));
  expect(history.indicator.value).toBeUndefined();
});

test("the foreground notice polls only when active and resumes with a fresh read on focus", async () => {
  vi.useFakeTimers();
  const focus = vi.spyOn(document, "hasFocus").mockReturnValue(false);
  vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
  const old = occurrence("old");
  const latest = occurrence("latest");
  native
    .mockResolvedValueOnce(snapshot(true, old))
    .mockResolvedValueOnce(snapshot(true, latest))
    .mockResolvedValueOnce(snapshot(false, latest));
  const ready = ref(false);
  const history = createIncidentHistory();
  const root = document.createElement("div");
  const app = createApp({
    setup() {
      const notice = useIncidentIndicator(history, () => ready.value);
      return () => h("span", notice.value?.latestOccurrenceId ?? "");
    },
  });
  app.mount(root);
  try {
    ready.value = true;
    await vi.advanceTimersByTimeAsync(8_000);
    expect(native).not.toHaveBeenCalled();
    focus.mockReturnValue(true);
    window.dispatchEvent(new Event("focus"));
    await vi.advanceTimersByTimeAsync(0);
    expect(native).toHaveBeenCalledTimes(1);
    expect(root.textContent).toBe("");
    await vi.advanceTimersByTimeAsync(8_000);
    expect(root.textContent).toBe("latest");
    window.dispatchEvent(new Event("blur"));
    await nextTick();
    expect(root.textContent).toBe("");
    await vi.advanceTimersByTimeAsync(8_000);
    expect(native).toHaveBeenCalledTimes(2);
    document.dispatchEvent(new Event("visibilitychange"));
    await vi.advanceTimersByTimeAsync(8_001);
    expect(native).toHaveBeenCalledTimes(3);
    expect(root.textContent).toBe("");
  } finally {
    app.unmount();
  }
  window.dispatchEvent(new Event("focus"));
  await vi.advanceTimersByTimeAsync(8_000);
  expect(native).toHaveBeenCalledTimes(3);
});
