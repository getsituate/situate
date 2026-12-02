import {
  enableAutoUnmount,
  flushPromises,
  mount,
  type VueWrapper,
} from "@vue/test-utils";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { SituateLoading } from "@situate/ui";
import ActivityView from "./ActivityView.vue";
import { scheduleEvents, type ScheduleRow, type ScheduleRun } from "./model";
import AgendaRow from "./AgendaRow.vue";
import ErrorDialog from "../errors/ErrorDialog.vue";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

const devices = [
  { id: "local", name: "Studio Mac" },
  { id: "other", name: "Notebook" },
];
const baseTime = new Date(2026, 10, 29, 10);
const day = (offset: number) => +new Date(2026, 10, 29 + offset, 11);
const empty = {
  currentDevice: "local",
  devices,
  schedules: [] as ScheduleRow[],
};
const brief: ScheduleRow = {
  plugin: "notes",
  id: "brief",
  title: "Morning brief",
  description: "Summarize the garden notes.",
  rule: {
    kind: "weekly",
    time: "08:00",
    weekdays: [2, 1, 1],
    timeZone: "Europe/Berlin",
  },
  paused: false,
  unavailable: false,
  runVersion: "fixture-version",
  next: day(0),
  devices: ["local"],
  allowMultipleDevices: true,
  runs: [],
  olderRuns: null,
};
function button(wrapper: VueWrapper, key: string) {
  const match = wrapper
    .findAll("button")
    .find((item) => item.text() === `⟦${key}⟧`);
  expect(match).toBeDefined();
  return match!;
}
function snapshot(...rows: ScheduleRow[]) {
  return { ...empty, schedules: rows };
}
function run(
  status: ScheduleRun["status"],
  conversation: string | null = null,
): ScheduleRun {
  return { status, conversation, device: "local", position: 1, due: day(-1) };
}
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

it("groups upcoming dates and leaves exceptions and held schedules collapsed", async () => {
  vi.useFakeTimers();
  vi.setSystemTime(baseTime);
  vi.mocked(invoke).mockResolvedValue(
    snapshot(
      {
        ...brief,
        id: "later",
        title: "Later",
        next: day(3),
        runs: [run("unknown")],
      },
      { ...brief, id: "second", title: "Second today", next: day(0) + 60_000 },
      {
        ...brief,
        id: "tomorrow",
        title: "Tomorrow's export",
        next: day(1),
        runs: [run("failed")],
      },
      { ...brief, runs: [run("skipped", "chat-1")] },
      { ...brief, id: "paused", next: null, paused: true },
      { ...brief, id: "unavailable", next: null, unavailable: true },
      { ...brief, id: "unassigned", next: null, devices: [] },
      { ...brief, id: "running", next: null, runs: [run("running")] },
      { ...brief, id: "ended", next: null },
    ),
  );
  const view = mount(ActivityView, { props: { workspaceId: "garden" } });
  await flushPromises();
  const headings = view.findAll(".activity-day h3");
  expect(headings).toHaveLength(3);
  expect(headings[0]!.text()).toContain("⟦scheduling.today⟧");
  expect(headings[0]!.attributes("aria-current")).toBe("date");
  expect(headings[1]!.text()).toContain("⟦scheduling.tomorrow⟧");
  expect(headings[2]!.text()).toContain("Wednesday");
  expect(
    view
      .findAll(".activity-day:first-of-type .activity-row-title")
      .map((row) => row.text()),
  ).toEqual(["Morning brief", "Second today"]);
  const groups = view.findAll<HTMLDetailsElement>(".activity-review details");
  expect(groups).toHaveLength(8);
  expect(groups.every((group) => !group.element.open)).toBe(true);
  for (const key of [
    "skipped",
    "failed",
    "unknown",
    "paused",
    "unavailable",
    "unassigned",
    "running",
    "ended",
  ])
    expect(
      groups.some((group) =>
        group.get("summary").text().includes(`⟦scheduling.${key}⟧`),
      ),
    ).toBe(true);
  const skipped = groups.find((group) =>
    group.get("summary").text().includes("⟦scheduling.skipped⟧"),
  )!;
  skipped.element.open = true;
  await skipped.get("button").trigger("click");
  expect(view.emitted("navigate")).toEqual([
    [{ kind: "conversation", conversationId: "chat-1" }],
  ]);
  vi.setSystemTime(day(1));
  await vi.advanceTimersByTimeAsync(10_000);
  expect(headings[1]!.attributes("aria-current")).toBe("date");
});

it("keeps a paused row reachable and refreshes after saving", async () => {
  const paused = snapshot({ ...brief, paused: true, next: null });
  vi.mocked(invoke).mockResolvedValueOnce(snapshot(brief));
  const view = mount(ActivityView, {
    props: { workspaceId: "garden" },
    attachTo: document.body,
  });
  await flushPromises();
  await view.get(".activity-trigger").trigger("click");
  const save = deferred<typeof paused>();
  vi.mocked(invoke)
    .mockReturnValueOnce(save.promise)
    .mockResolvedValueOnce(paused);
  await button(view, "scheduling.pause").trigger("click");
  expect(invoke).toHaveBeenLastCalledWith("plugin_schedules", {
    scope: "garden",
    request: {
      operation: "pause",
      plugin: "notes",
      schedule: "brief",
      paused: true,
    },
  });
  const onChange = vi.mocked(listen).mock.calls[0]![1];
  onChange({ event: scheduleEvents, id: 1, payload: "another-workspace" });
  onChange({ event: scheduleEvents, id: 1, payload: "garden" });
  expect(invoke).toHaveBeenCalledTimes(2);
  save.resolve(paused);
  await flushPromises();
  expect(invoke).toHaveBeenCalledTimes(3);
  expect(view.text()).toContain("⟦scheduling.noUpcoming⟧");
  expect(view.get("details").element.open).toBe(true);
  expect(document.activeElement).toBe(view.get(".activity-trigger").element);
  await view.get(".activity-trigger").trigger("click");
  vi.mocked(invoke).mockResolvedValueOnce(snapshot(brief));
  await button(view, "scheduling.resume").trigger("click");
  await flushPromises();
  expect(view.find("time").exists()).toBe(true);
  expect(view.find(".activity-review").exists()).toBe(false);
});

it("keeps device choices after a save error and restores focus after retry", async () => {
  const both = { ...brief, devices: ["local", "other"] };
  vi.mocked(invoke).mockResolvedValueOnce(snapshot(brief));
  const view = mount(ActivityView, {
    props: { workspaceId: "garden" },
    attachTo: document.body,
  });
  await flushPromises();
  await view.get(".activity-trigger").trigger("click");
  await button(view, "scheduling.devices").trigger("click");
  expect(document.activeElement).toBe(view.get("fieldset").element);
  const [local, other] = view.findAll<HTMLInputElement>(
    'input[type="checkbox"]',
  );
  expect(local!.element.checked).toBe(true);
  expect(other!.element.checked).toBe(false);
  await local!.setValue(false);
  expect(button(view, "scheduling.save").attributes()).toHaveProperty(
    "disabled",
  );
  await local!.setValue(true);
  await other!.setValue(true);
  vi.mocked(invoke).mockRejectedValueOnce(
    "native.scheduling.storageUnavailable",
  );
  await button(view, "scheduling.save").trigger("click");
  await flushPromises();
  expect(view.getComponent(ErrorDialog).props("open")).toBe(true);
  expect(other!.element.checked).toBe(true);
  view.getComponent(ErrorDialog).vm.$emit("dismiss");
  await flushPromises();
  vi.mocked(invoke).mockResolvedValueOnce(snapshot(both));
  await button(view, "scheduling.save").trigger("click");
  await flushPromises();
  expect(invoke).toHaveBeenLastCalledWith("plugin_schedules", {
    scope: "garden",
    request: {
      operation: "devices",
      plugin: "notes",
      schedule: "brief",
      devices: both.devices,
    },
  });
  expect(view.find("fieldset").exists()).toBe(false);
  expect(document.activeElement).toBe(
    button(view, "scheduling.devices").element,
  );
});

it("uses a single device when required and discards the draft when the row closes", async () => {
  const row = { ...brief, allowMultipleDevices: false, description: "" };
  const view = mount(AgendaRow, {
    props: {
      workspaceId: "garden",
      row,
      devices,
      currentDevice: "local",
      open: true,
      busy: false,
      starting: false,
    },
  });
  await button(view, "scheduling.devices").trigger("click");
  let [local, other] = view.findAll<HTMLInputElement>('input[type="radio"]');
  await other!.setValue(true);
  expect(local!.element.checked).toBe(false);
  expect(other!.element.checked).toBe(true);
  await view.setProps({ open: false });
  await view.setProps({ open: true });
  await button(view, "scheduling.devices").trigger("click");
  [local, other] = view.findAll<HTMLInputElement>('input[type="radio"]');
  expect(local!.element.checked).toBe(true);
  expect(other!.element.checked).toBe(false);
  await view.get("fieldset").trigger("keydown", { key: "Escape" });
  expect(view.find("fieldset").exists()).toBe(false);
  expect(view.emitted("change")).toBeUndefined();
});

it("identifies a schedule assigned elsewhere and offers no manual start when no device is selected", async () => {
  const view = mount(AgendaRow, {
    props: {
      workspaceId: "garden",
      row: { ...brief, devices: ["other"] },
      devices,
      currentDevice: "local",
      open: true,
      busy: false,
      starting: false,
    },
  });
  expect(view.get(".activity-device-notice").text()).toBe(
    '⟦scheduling.runsOnDevices:{"devices":"Notebook"}⟧',
  );
  expect(view.text()).not.toContain("⟦scheduling.runNow⟧");
  await view.setProps({ row: { ...brief, devices: [] } });
  expect(view.text()).toContain("⟦scheduling.unassigned⟧");
  expect(view.text()).not.toContain("⟦scheduling.runNow⟧");
});

it("selects the local manual result without treating an automatic run as manual", async () => {
  const view = mount(AgendaRow, {
    props: {
      workspaceId: "garden",
      row: {
        ...brief,
        runs: [
          run("skipped"),
          { ...run("failed"), manual: true, device: "other" },
          { ...run("completed"), manual: true },
        ],
      },
      devices,
      currentDevice: "local",
      open: true,
      busy: false,
      starting: false,
    },
  });
  const control = button(view, "scheduling.runNow").element;
  const repeat = new KeyboardEvent("keydown", {
    key: "Enter",
    repeat: true,
    cancelable: true,
  });
  const firstPress = new KeyboardEvent("keydown", {
    key: "Enter",
    cancelable: true,
  });
  expect(control.dispatchEvent(repeat)).toBe(false);
  expect(control.dispatchEvent(firstPress)).toBe(true);
  expect(view.get(".activity-run-status").text()).toBe(
    "⟦scheduling.completed⟧",
  );
});

it("keeps manual and automatic exceptions visible even outside the first page of history", async () => {
  const manual = { ...run("unknown"), manual: true };
  vi.mocked(invoke).mockResolvedValue(
    snapshot({
      ...brief,
      runs: [run("skipped")],
      latestRuns: [run("skipped"), manual],
    }),
  );
  const view = mount(ActivityView, { props: { workspaceId: "garden" } });
  await flushPromises();
  const groups = view.findAll(".activity-review details");
  expect(groups.map((group) => group.get("summary").text())).toEqual([
    "⟦scheduling.skipped⟧1",
    "⟦scheduling.unknown⟧1",
  ]);
  expect(groups[0]?.text()).not.toContain("⟦scheduling.manualRun⟧");
  expect(groups[1]?.text()).toContain("⟦scheduling.manualRun⟧");
});

it("waits for native admission before showing a run as running", async () => {
  vi.mocked(invoke).mockResolvedValue(snapshot(brief));
  const view = mount(ActivityView, { props: { workspaceId: "garden" } });
  await flushPromises();
  await view.get(".activity-trigger").trigger("click");
  const accepted = deferred<void>();
  vi.mocked(invoke)
    .mockReturnValueOnce(accepted.promise)
    .mockResolvedValueOnce(snapshot({ ...brief, runningHere: true }));
  const runNow = button(view, "scheduling.runNow");
  runNow.element.dispatchEvent(new MouseEvent("click", { detail: 2 }));
  expect(invoke).toHaveBeenCalledTimes(1);
  await runNow.trigger("click");
  const starting = button(view, "scheduling.startingRun");
  expect(starting.attributes("aria-disabled")).toBe("true");
  await starting.trigger("click");
  expect(invoke).toHaveBeenCalledTimes(2);
  expect(invoke).toHaveBeenLastCalledWith("plugin_schedule_run_now", {
    scope: "garden",
    plugin: "notes",
    schedule: "brief",
    expectedVersion: "fixture-version",
  });
  accepted.resolve();
  await flushPromises();
  expect(
    button(view, "scheduling.runningRun").attributes("aria-disabled"),
  ).toBe("true");
});

it("restores focus when native readback moves the running schedule to a different day", async () => {
  vi.mocked(invoke).mockResolvedValueOnce(snapshot(brief));
  const view = mount(ActivityView, {
    props: { workspaceId: "garden" },
    attachTo: document.body,
  });
  await flushPromises();
  await view.get(".activity-trigger").trigger("click");
  const old = button(view, "scheduling.runNow");
  (old.element as HTMLButtonElement).focus();
  vi.mocked(invoke)
    .mockResolvedValueOnce(undefined)
    .mockResolvedValueOnce(
      snapshot({ ...brief, next: day(7), runningHere: true }),
    );
  await old.trigger("click");
  await flushPromises();
  expect(old.element.isConnected).toBe(false);
  expect(document.activeElement).toBe(
    button(view, "scheduling.runningRun").element,
  );
});

it("allows a paused activity to start without sending a resume request", async () => {
  vi.mocked(invoke).mockResolvedValueOnce(
    snapshot({ ...brief, paused: true, next: null }),
  );
  const view = mount(ActivityView, {
    props: { workspaceId: "garden" },
    attachTo: document.body,
  });
  await flushPromises();
  const held = view.get<HTMLDetailsElement>(".activity-review details");
  held.element.open = true;
  await held.trigger("toggle");
  await view.get(".activity-trigger").trigger("click");
  vi.mocked(invoke).mockRejectedValueOnce("native.scheduling.alreadyRunning");
  await button(view, "scheduling.runNow").trigger("click");
  await flushPromises();
  expect(invoke).toHaveBeenCalledTimes(2);
  expect(invoke).toHaveBeenLastCalledWith("plugin_schedule_run_now", {
    scope: "garden",
    plugin: "notes",
    schedule: "brief",
    expectedVersion: "fixture-version",
  });
  expect(view.getComponent(ErrorDialog).props("message")).toBe(
    "⟦native.scheduling.alreadyRunning⟧",
  );
  expect(button(view, "scheduling.resume").exists()).toBe(true);
});

it("returns focus to Activity if a stale start refresh removes the schedule", async () => {
  vi.mocked(invoke).mockResolvedValueOnce(snapshot(brief));
  const view = mount(ActivityView, {
    props: { workspaceId: "garden" },
    attachTo: document.body,
  });
  await flushPromises();
  await view.get(".activity-trigger").trigger("click");
  const runNow = button(view, "scheduling.runNow");
  (runNow.element as HTMLButtonElement).focus();
  vi.mocked(invoke)
    .mockRejectedValueOnce("native.scheduling.changed")
    .mockResolvedValueOnce(empty);
  await runNow.trigger("click");
  await flushPromises();
  const dialog = view.getComponent(ErrorDialog);
  expect(dialog.props("open")).toBe(true);
  expect(view.find(".activity-trigger").exists()).toBe(false);
  dialog.vm.$emit("dismiss");
  await flushPromises();
  expect(dialog.props("open")).toBe(false);
  expect(document.activeElement).toBe(view.get("h1").element);
});

it("rejects a stale start and refreshes the schedule before another attempt", async () => {
  vi.mocked(invoke).mockResolvedValueOnce(snapshot(brief));
  const view = mount(ActivityView, { props: { workspaceId: "garden" } });
  await flushPromises();
  await view.get(".activity-trigger").trigger("click");
  vi.mocked(invoke)
    .mockRejectedValueOnce("native.scheduling.changed")
    .mockResolvedValueOnce(
      snapshot({ ...brief, title: "Revised brief", runVersion: "updated" }),
    );
  await button(view, "scheduling.runNow").trigger("click");
  await flushPromises();
  expect(view.getComponent(ErrorDialog).props("message")).toBe(
    "⟦native.scheduling.changed⟧",
  );
  expect(view.get(".activity-trigger").text()).toContain("Revised brief");
  expect(invoke).toHaveBeenLastCalledWith("plugin_schedules", {
    scope: "garden",
    request: { operation: "list" },
  });
});

it("offers recovery without showing an empty agenda after a failed read", async () => {
  vi.mocked(invoke).mockRejectedValueOnce(
    "native.scheduling.storageUnavailable",
  );
  const view = mount(ActivityView, { props: { workspaceId: "garden" } });
  await flushPromises();
  expect(view.text()).toContain("⟦layoutHost.viewUnavailable⟧");
  expect(view.text()).not.toContain("⟦scheduling.empty⟧");
  expect(view.find("header img").exists()).toBe(false);
  await button(view, "layoutHost.chooseView").trigger("click");
  expect(view.emitted("leave")).toEqual([[]]);
  await button(view, "layoutHost.retry").trigger("click");
  await flushPromises();
  expect(view.text()).toContain("⟦scheduling.empty⟧");
});

it("reports partial data separately from a successful edit", async () => {
  vi.mocked(invoke).mockResolvedValueOnce({
    ...snapshot(brief),
    storageUnavailable: true,
  });
  const view = mount(ActivityView, { props: { workspaceId: "garden" } });
  await flushPromises();
  const error = view.getComponent(ErrorDialog);
  expect(error.props("title")).toBe("⟦scheduling.incompleteList⟧");
  error.vm.$emit("dismiss");
  await flushPromises();
  expect(error.props("open")).toBe(false);
  await view.get(".activity-trigger").trigger("click");
  vi.mocked(invoke).mockResolvedValueOnce({
    ...snapshot({ ...brief, next: null, paused: true }),
    storageUnavailable: true,
  });
  await button(view, "scheduling.pause").trigger("click");
  await flushPromises();
  expect(error.props("open")).toBe(false);
  expect(view.text()).toContain("⟦scheduling.paused⟧");
});
