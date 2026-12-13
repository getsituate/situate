import { invoke } from "@tauri-apps/api/core";
import { afterEach, expect, it, vi } from "vitest";
import {
  closeFirstDay,
  dismissFirstStep,
  firstDayHasTasks,
  firstDayState,
  loadFirstDay,
  recommendedFirstSteps,
  remainingFirstSteps,
  setFirstStepsVisible,
  startFirstStep,
  updateFirstDay,
  type FirstDayRecord,
  type FirstDaySnapshot,
} from "./first-day";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const ipc = vi.mocked(invoke);
const scope = "garden";
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((yes, no) => {
    resolve = yes;
    reject = no;
  });
  return { promise, resolve, reject };
}
function stored(
  revision: string,
  patch: Partial<FirstDayRecord> = {},
): FirstDaySnapshot {
  return {
    revision,
    record: {
      stage: "complete",
      context: "",
      started: {},
      showSuggestions: true,
      ...patch,
    },
    verified: true,
  };
}
afterEach(() => {
  closeFirstDay([]);
  ipc.mockReset();
});

it("offers the capture guide or task view only with known task evidence", () => {
  const record = stored("0").record!;
  expect(remainingFirstSteps(record, null)).not.toContain("captureTask");
  expect(remainingFirstSteps(record, null)).not.toContain("taskView");
  expect(remainingFirstSteps(record, false)).toContain("captureTask");
  expect(remainingFirstSteps(record, true)).toContain("taskView");
  expect(remainingFirstSteps(record, true)).not.toContain("captureTask");
  expect(
    remainingFirstSteps({ ...record, started: { taskView: "draft" } }, true),
  ).not.toContain("taskView");
});

it("ranks every unused suggestion and skips steps taken out of order", () => {
  const record = stored("0", {
    started: {
      workingMethod: "method",
      taskView: "view",
      theme: "theme",
      documents: "documents",
    },
  }).record!;
  expect(remainingFirstSteps(record, true)).toEqual([
    "notes",
    "email",
    "plugins",
  ]);
  expect(remainingFirstSteps(record, null)).toEqual([
    "notes",
    "email",
    "plugins",
  ]);
  expect(remainingFirstSteps(stored("0").record, false).slice(0, 3)).toEqual([
    "workingMethod",
    "captureTask",
    "notes",
  ]);
});

it.each([false, true, null])(
  "offers working rules and notes import together for task status %s",
  (hasTasks) => {
    const record = stored("0").record!;
    expect(
      recommendedFirstSteps(remainingFirstSteps(record, hasTasks), hasTasks),
    ).toEqual(["workingMethod", "notes"]);
  },
);

it("still recommends the working method when notes import was started or dismissed first", () => {
  const started = stored("0", { started: { notes: "import-draft" } }).record!;
  const dismissed = stored("0", { dismissed: ["notes"] }).record!;
  for (const record of [started, dismissed]) {
    expect(
      recommendedFirstSteps(remainingFirstSteps(record, false), false),
    ).toEqual(["workingMethod"]);
  }
});

it("offers the three independent starting points after the working method, then the task view", () => {
  const record = stored("0", { started: { workingMethod: "rule" } }).record!;
  expect(
    recommendedFirstSteps(remainingFirstSteps(record, false), false),
  ).toEqual(["captureTask", "notes", "theme"]);
  expect(
    recommendedFirstSteps(remainingFirstSteps(record, true), true),
  ).toEqual(["taskView"]);
  expect(
    recommendedFirstSteps(remainingFirstSteps(record, null), null),
  ).toEqual(["notes"]);
  const withDismissals: FirstDayRecord = {
    ...record,
    dismissed: ["notes", "taskView"],
  };
  expect(
    recommendedFirstSteps(remainingFirstSteps(withDismissals, false), false),
  ).toEqual(["captureTask", "theme"]);
  expect(
    recommendedFirstSteps(remainingFirstSteps(withDismissals, true), true),
  ).toEqual(["theme"]);
});

it("accepts progress from another version without offering suggestions it does not know", async () => {
  ipc.mockResolvedValueOnce(
    stored("0", {
      started: { "windows.quickAction": "retained-draft" },
      dismissed: ["windows.filePicker", "workingMethod"],
    }),
  );
  const { record } = await loadFirstDay(scope);
  expect(remainingFirstSteps(record, false)).toEqual([
    "captureTask",
    "notes",
    "theme",
    "email",
    "documents",
    "plugins",
  ]);
});

it("dismisses a suggestion after a chat migrated the setup text", async () => {
  ipc
    .mockResolvedValueOnce(stored("setup", { context: "Garden notes" }))
    .mockResolvedValueOnce(stored("migrated"))
    .mockResolvedValueOnce(stored("done", { dismissed: ["notes"] }));
  await loadFirstDay(scope);
  await dismissFirstStep(scope, "notes");
  expect(ipc).toHaveBeenLastCalledWith("first_day_update", {
    scope,
    expectedRevision: "migrated",
    action: { type: "dismissSuggestion", suggestion: "notes" },
  });
});

it("serializes individual dismissals without starting or replacing conversations", async () => {
  const record = { started: { workingMethod: "existing-draft" } };
  const first = deferred<FirstDaySnapshot>();
  ipc
    .mockResolvedValueOnce(stored("0", record))
    .mockReturnValueOnce(first.promise)
    .mockResolvedValueOnce(
      stored("2", { ...record, dismissed: ["notes", "captureTask"] }),
    );
  await loadFirstDay(scope);
  const a = dismissFirstStep(scope, "notes");
  const b = dismissFirstStep(scope, "captureTask");
  expect([...firstDayState(scope).dismissing]).toEqual([
    "notes",
    "captureTask",
  ]);
  await vi.waitFor(() => expect(ipc).toHaveBeenCalledTimes(2));
  first.resolve(stored("1", { ...record, dismissed: ["notes"] }));
  await Promise.all([a, b]);
  expect(ipc).toHaveBeenNthCalledWith(3, "first_day_update", {
    scope,
    expectedRevision: "1",
    action: { type: "dismissSuggestion", suggestion: "captureTask" },
  });
  const result = firstDayState(scope);
  expect(result.snapshot?.record).toMatchObject({
    ...record,
    dismissed: ["notes", "captureTask"],
  });
  expect(result.dismissing.size).toBe(0);
});

it("restores a rejected dismissal but accepts one confirmed on readback", async () => {
  const initial = stored("0");
  ipc
    .mockResolvedValueOnce(initial)
    .mockRejectedValueOnce("native.onboarding.storage.failed")
    .mockResolvedValueOnce(initial)
    .mockRejectedValueOnce("native.onboarding.storage.durability")
    .mockResolvedValueOnce(stored("1", { dismissed: ["notes"] }));
  await loadFirstDay(scope);
  await expect(dismissFirstStep(scope, "notes")).rejects.toThrow(
    "firstSteps.dismissFailed",
  );
  expect(firstDayState(scope).dismissing.size).toBe(0);
  expect(
    remainingFirstSteps(firstDayState(scope).snapshot?.record, false),
  ).toContain("notes");
  await expect(dismissFirstStep(scope, "notes")).resolves.toBeUndefined();
  expect(
    remainingFirstSteps(firstDayState(scope).snapshot?.record, false),
  ).not.toContain("notes");
});

it("shares an in-flight task check, then reads again for a new conversation", async () => {
  const first = deferred<boolean>();
  ipc.mockReturnValueOnce(first.promise).mockResolvedValueOnce(true);
  const a = firstDayHasTasks(scope);
  const b = firstDayHasTasks(scope);
  expect(ipc).toHaveBeenCalledTimes(1);
  first.resolve(false);
  await expect(Promise.all([a, b])).resolves.toEqual([false, false]);
  await expect(firstDayHasTasks(scope)).resolves.toBe(true);
});

it("updates the host and chat cache with the same snapshot, without making legacy workspaces eligible", async () => {
  ipc
    .mockResolvedValueOnce({ record: null, revision: null })
    .mockResolvedValueOnce(stored("before", { stage: "about" }))
    .mockResolvedValueOnce(stored("after", { context: "Garden notes" }));
  expect(await loadFirstDay("legacy")).toEqual({
    record: null,
    revision: null,
  });
  await loadFirstDay(scope);
  const cached = firstDayState(scope);
  await updateFirstDay(scope, "before", {
    type: "complete",
    context: "Garden notes",
  });
  expect(cached.snapshot).toEqual(stored("after", { context: "Garden notes" }));
  expect(firstDayState("legacy").snapshot?.record).toBeNull();
});

it("writes rapid opposing visibility changes in order using the latest revision", async () => {
  const hide = deferred<FirstDaySnapshot>();
  const shown = stored("shown");
  const hidden = stored("hidden", { showSuggestions: false });
  ipc
    .mockResolvedValueOnce(stored("initial"))
    .mockReturnValueOnce(hide.promise)
    .mockResolvedValueOnce(shown);
  await loadFirstDay(scope);
  const first = setFirstStepsVisible(scope, false);
  expect(firstDayState(scope).desiredVisibility).toBe(false);
  await vi.waitFor(() => expect(ipc).toHaveBeenCalledTimes(2));
  const last = setFirstStepsVisible(scope, true);
  expect(firstDayState(scope).desiredVisibility).toBe(true);
  hide.resolve(hidden);
  await Promise.all([first, last]);
  expect(ipc.mock.calls.slice(1)).toEqual([
    [
      "first_day_update",
      {
        scope,
        expectedRevision: "initial",
        action: { type: "showSuggestions", visible: false },
      },
    ],
    [
      "first_day_update",
      {
        scope,
        expectedRevision: "hidden",
        action: { type: "showSuggestions", visible: true },
      },
    ],
  ]);
  expect(firstDayState(scope).snapshot).toEqual(shown);
  expect(firstDayState(scope).desiredVisibility).toBeUndefined();
});

it("reads back an uncertain write before saving a newer visibility choice", async () => {
  const hide = deferred<FirstDaySnapshot>();
  ipc
    .mockResolvedValueOnce(stored("initial"))
    .mockReturnValueOnce(hide.promise)
    .mockRejectedValueOnce(new Error("unreadable"))
    .mockResolvedValueOnce(stored("hidden", { showSuggestions: false }))
    .mockResolvedValueOnce(stored("shown"));
  await loadFirstDay(scope);
  const first = setFirstStepsVisible(scope, false);
  await vi.waitFor(() => expect(ipc).toHaveBeenCalledTimes(2));
  const last = setFirstStepsVisible(scope, true);
  hide.reject(new Error("unconfirmed"));
  await Promise.all([first, last]);
  expect(ipc).toHaveBeenLastCalledWith("first_day_update", {
    scope,
    expectedRevision: "hidden",
    action: { type: "showSuggestions", visible: true },
  });
  expect(firstDayState(scope).snapshot).toEqual(stored("shown"));
});

it("finds the durable draft after an uncertain suggestion start instead of creating another", async () => {
  const after = stored("after", { started: { email: "draft-1" } });
  ipc
    .mockResolvedValueOnce(stored("before"))
    .mockRejectedValueOnce(new Error("unconfirmed"))
    .mockResolvedValueOnce(after);
  await loadFirstDay(scope);
  await expect(startFirstStep(scope, "email")).resolves.toBe("draft-1");
  await expect(startFirstStep(scope, "email")).resolves.toBe("draft-1");
  expect(firstDayState(scope).snapshot).toEqual(after);
  expect(ipc.mock.calls.map(([command]) => command)).toEqual([
    "first_day_load",
    "first_day_start_suggestion",
    "first_day_load",
  ]);
});

it("does not run queued writes or republish stale state after a workspace closes", async () => {
  const load = deferred<FirstDaySnapshot>();
  ipc
    .mockReturnValueOnce(load.promise)
    .mockResolvedValueOnce(stored("reopened"));
  const pending = loadFirstDay(scope);
  await vi.waitFor(() => expect(ipc).toHaveBeenCalledTimes(1));
  const update = updateFirstDay(scope, "old", {
    type: "showSuggestions",
    visible: false,
  });
  const rejected = expect(update).rejects.toThrow(
    "layoutHost.workspaceUnavailable",
  );
  closeFirstDay([]);
  await loadFirstDay(scope);
  load.resolve(stored("old"));
  await pending;
  await rejected;
  expect(firstDayState(scope).snapshot).toEqual(stored("reopened"));
  expect(ipc.mock.calls.map(([command]) => command)).toEqual([
    "first_day_load",
    "first_day_load",
  ]);
});
