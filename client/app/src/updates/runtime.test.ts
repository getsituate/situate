import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  answerQuitProbe,
  observeReturnActivity,
  automaticInstall,
  preferenceFailed,
  setAutomaticInstall,
  checkUpdates,
  initializeUpdates,
  installUpdate,
  stopUpdatesListeners,
  updateReady,
  updates,
  updateRequestError,
  updateRequestPending,
  type UpdateSnapshot,
} from "./runtime";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));
const snapshot: UpdateSnapshot = {
  supported: true,
  installedVersion: "1.0.0",
  phase: "current",
  availableVersion: null,
  artifactId: null,
  downloadedBytes: 0,
  totalBytes: null,
  lastSuccessfulCheck: null,
  error: null,
  runningActions: false,
  automaticInstall: true,
  preferenceConfirmed: true,
  preferenceRevision: 0,
};
let changed: (event: { payload: UpdateSnapshot }) => void;
const unlisten = vi.fn();
beforeEach(() => {
  vi.resetAllMocks();
  Object.assign(updates, snapshot);
  updateRequestError.value = null;
  preferenceFailed.value = false;
  updateRequestPending.value = false;
  vi.mocked(listen).mockImplementation(async (_event, callback) => {
    changed = callback as typeof changed;
    return unlisten;
  });
  vi.mocked(invoke).mockResolvedValue(snapshot);
});
afterEach(stopUpdatesListeners);
it("invalidates the idle interval on dialogs and input and removes activity listeners", async () => {
  updates.phase = "ready";
  const stop = observeReturnActivity(() => true);
  const dialog = document.createElement("dialog");
  try {
    dialog.open = true;
    document.body.append(dialog);
    await Promise.resolve();
    dialog.remove();
    await Promise.resolve();
    window.dispatchEvent(new Event("focus"));
    window.dispatchEvent(new KeyboardEvent("keydown"));
    expect(vi.mocked(invoke).mock.calls).toEqual(
      [true, false, true, true].map((idle) => [
        "updates_window_activity",
        { idle },
      ]),
    );
  } finally {
    dialog.remove();
    stop();
  }
  vi.mocked(invoke).mockClear();
  window.dispatchEvent(new Event("focus"));
  window.dispatchEvent(new Event("pointerdown"));
  expect(invoke).not.toHaveBeenCalled();
});
it("serializes opposing preferences without reverting the switch on stale events", async () => {
  await initializeUpdates();
  let resolve!: (value: UpdateSnapshot) => void;
  const first = new Promise<UpdateSnapshot>((done) => {
    resolve = done;
  });
  const off = { ...snapshot, automaticInstall: false, preferenceRevision: 1 };
  const on = { ...snapshot, preferenceRevision: 2 };
  vi.mocked(invoke)
    .mockClear()
    .mockReturnValueOnce(first)
    .mockResolvedValueOnce(on);
  const saving = setAutomaticInstall(false);
  expect(automaticInstall.value).toBe(false);
  await setAutomaticInstall(true);
  changed({ payload: off });
  expect(automaticInstall.value).toBe(true);
  expect(invoke).toHaveBeenCalledOnce();
  resolve(off);
  await saving;
  expect(vi.mocked(invoke).mock.calls).toEqual([
    ["updates_set_automatic_install", { enabled: false }],
    ["updates_set_automatic_install", { enabled: true }],
  ]);
  changed({ payload: off });
  expect(updates.automaticInstall).toBe(true);
  expect(preferenceFailed.value).toBe(false);
});
it("vetoes automatic installation while a dialog, dictation or preference change is pending", async () => {
  const dialog = document.createElement("dialog");
  dialog.open = true;
  document.body.append(dialog);
  await answerQuitProbe("dialog", false);
  dialog.remove();
  await answerQuitProbe("recording", true);
  await answerQuitProbe("idle", false);
  const saving = setAutomaticInstall(false);
  await answerQuitProbe("saving", false);
  await saving;
  expect(
    vi
      .mocked(invoke)
      .mock.calls.filter(([name]) => name === "updates_quit_ready"),
  ).toEqual([
    ["updates_quit_ready", { token: "dialog", ready: false }],
    ["updates_quit_ready", { token: "recording", ready: false }],
    ["updates_quit_ready", { token: "idle", ready: true }],
    ["updates_quit_ready", { token: "saving", ready: false }],
  ]);
});
it("reads back the authoritative preference when a reply was lost", async () => {
  vi.mocked(invoke)
    .mockRejectedValueOnce("lost")
    .mockResolvedValueOnce({
      ...snapshot,
      automaticInstall: false,
      preferenceRevision: 1,
    });
  await setAutomaticInstall(false);
  expect(invoke).toHaveBeenLastCalledWith("updates_snapshot");
  expect(automaticInstall.value).toBe(false);
  expect(preferenceFailed.value).toBe(false);
});
it("subscribes before readback and never overwrites a newer event with the startup snapshot", async () => {
  let resolve!: (value: UpdateSnapshot) => void;
  vi.mocked(invoke).mockImplementation(
    () =>
      new Promise((done) => {
        resolve = done;
      }),
  );
  const startup = initializeUpdates();
  await vi.waitFor(() =>
    expect(invoke).toHaveBeenCalledWith("updates_snapshot"),
  );
  changed({
    payload: { ...snapshot, phase: "downloading", downloadedBytes: 24 },
  });
  resolve(snapshot);
  await startup;
  expect(updates.phase).toBe("downloading");
  expect(updates.downloadedBytes).toBe(24);
});
it("cleans up a listener whose registration completes after unmount", async () => {
  let resolve!: (value: typeof unlisten) => void;
  vi.mocked(listen).mockImplementation(
    () =>
      new Promise((done) => {
        resolve = done;
      }),
  );
  const startup = initializeUpdates();
  stopUpdatesListeners();
  resolve(unlisten);
  await startup;
  expect(unlisten).toHaveBeenCalledOnce();
  expect(invoke).not.toHaveBeenCalled();
});
it("ignores late events and readback after cleanup", async () => {
  await initializeUpdates();
  stopUpdatesListeners();
  changed({ payload: { ...snapshot, phase: "ready" } });
  expect(updates.phase).toBe("current");
  expect(unlisten).toHaveBeenCalledOnce();
});
it("keeps unsupported variants from manual check and installation IPC", async () => {
  updates.supported = false;
  await setAutomaticInstall(false);
  expect(await checkUpdates()).toBe(false);
  expect(await installUpdate("artifact-b", true)).toBe(false);
  expect(invoke).not.toHaveBeenCalled();
});
it("reports manual errors without inventing native state and retries explicitly", async () => {
  vi.mocked(invoke).mockRejectedValueOnce("native.updates.checkFailed");
  expect(await checkUpdates()).toBe(false);
  expect(updateRequestError.value).toBe("native.updates.checkFailed");
  expect(updates.phase).toBe("current");
  expect(await checkUpdates()).toBe(true);
  expect(updateRequestError.value).toBeNull();
});
it.each(["1.2.0", "1.1.0"])(
  "rejects a captured target after a background replacement at version %s",
  async (availableVersion) => {
    await initializeUpdates();
    changed({
      payload: {
        ...snapshot,
        phase: "ready",
        availableVersion: "1.1.0",
        artifactId: "artifact-b",
      },
    });
    const captured = updates.artifactId!;
    changed({
      payload: {
        ...snapshot,
        phase: "ready",
        availableVersion,
        artifactId: "artifact-c",
      },
    });
    vi.mocked(invoke).mockClear();
    expect(await installUpdate(captured, true)).toBe(false);
    expect(invoke).not.toHaveBeenCalled();
    expect(updateRequestError.value).toBe("native.updates.changed");
    expect(await installUpdate("artifact-c", false)).toBe(true);
    expect(invoke).toHaveBeenCalledWith("updates_install", {
      artifactId: "artifact-c",
      abortRunning: false,
    });
  },
);
it("requires a native artifact identity for readiness and installation", async () => {
  updates.phase = "ready";
  expect(updateReady()).toBe(false);
  expect(await installUpdate("artifact-b", true)).toBe(false);
  expect(invoke).not.toHaveBeenCalled();
  updates.artifactId = "artifact-b";
  expect(updateReady()).toBe(true);
});
it("force implies stopping actions without bypassing artifact validation", async () => {
  updates.phase = "ready";
  updates.artifactId = "artifact-b";
  await installUpdate("artifact-b", false, true);
  expect(invoke).toHaveBeenLastCalledWith("updates_install", {
    artifactId: "artifact-b",
    abortRunning: true,
    force: true,
  });
  vi.mocked(invoke).mockClear();
  expect(await installUpdate("stale", true, true)).toBe(false);
  expect(invoke).not.toHaveBeenCalled();
});
it("sends only explicit abort consent and keeps a verified package after failure", async () => {
  updates.phase = "ready";
  updates.artifactId = "artifact-b";
  vi.mocked(invoke).mockRejectedValue("native.updates.installFailed");
  await installUpdate("artifact-b", false);
  expect(invoke).toHaveBeenLastCalledWith("updates_install", {
    artifactId: "artifact-b",
    abortRunning: false,
  });
  expect(updates.phase).toBe("ready");
  await installUpdate("artifact-b", true);
  expect(invoke).toHaveBeenLastCalledWith("updates_install", {
    artifactId: "artifact-b",
    abortRunning: true,
  });
});
