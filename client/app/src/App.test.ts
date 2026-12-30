import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { defineComponent, h, onMounted, onUpdated } from "vue";
import { newOnboardingRecord } from "./onboarding/types";
import { onBackButtonPress } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { LifecycleCoordinator } from "./lifecycle";
import { updates } from "./updates/runtime";
import App from "./App.vue";
import { SituatePopover } from "@situate/ui";
import { retainWorkspaceUi } from "./layout/runtime";
import { closeChats } from "./ai/chat";
import { action, snapshot } from "./workspaces/api";
import { filesRequest } from "./files/api";
import {
  releaseWorkspace,
  retainedWorkspaces,
  workspaceSession,
} from "./files/sessions";

vi.mock("./files/api", async (original) => ({
  ...(await original<typeof import("./files/api")>()),
  filesRequest: vi.fn(async ({ operation }: { operation: string }) =>
    operation === "snapshot"
      ? {
          status: "ok",
          snapshot: { writable: true, reason: null, entries: [], drafts: [] },
        }
      : { status: "ok" },
  ),
}));

vi.mock("@tauri-apps/api/core", () => ({
  isTauri: () => true,
  invoke: vi.fn(async (command, args) =>
    command === "analytics_preference"
      ? null
      : command === "plugin_executor"
        ? (args?.request as { operation: string })?.operation === "activity"
          ? { runningActions: 0 }
          : (args?.request as { operation: string })?.operation === "snapshot"
            ? { plugins: [], unavailable: [] }
            : (args?.request as { operation: string })?.operation === "stop"
              ? undefined
              : []
        : command === "plugin_runtime"
          ? { plugins: [], revision: null }
          : command === "layout_load"
            ? { revision: null, data: null }
            : command === "layout_save"
              ? { revision: "layout-1", data: args.data }
              : command === "localization_snapshot"
                ? {
                    language: "en",
                    formats: { time: "12", date: "mdy", number: "dot-comma" },
                    writable: true,
                  }
                : command === "onboarding_load"
                  ? { record: null, revision: null, writable: true }
                  : undefined,
  ),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async () => vi.fn()),
}));
vi.mock("@tauri-apps/api/app", () => ({
  onBackButtonPress: vi.fn(async () => ({ unregister: vi.fn() })),
}));
vi.mock("./workspaces/api", async (original) => ({
  ...(await original<typeof import("./workspaces/api")>()),
  action: vi.fn(),
  snapshot: vi.fn(),
  chooseParent: vi.fn(async () => null),
}));

enableAutoUnmount(afterEach);
function openMenu(wrapper: ReturnType<typeof mount>) {
  return wrapper
    .findAll('[role="menu"]')
    .find((menu) => menu.element.matches(":popover-open"))!;
}
async function settleViews(): Promise<void> {
  await flushPromises();
  await vi.dynamicImportSettled();
  await flushPromises();
}
afterEach(() => {
  vi.useRealTimers();
  retainWorkspaceUi([]);
  closeChats([]);
  retainedWorkspaces().forEach(releaseWorkspace);
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  document.body.replaceChildren();
});
beforeEach(() => {
  const rectangle = HTMLElement.prototype.getBoundingClientRect;
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(
    function (this: HTMLElement) {
      return this instanceof HTMLButtonElement
        ? new DOMRect(32, 32, 44, 44)
        : rectangle.call(this);
    },
  );
  retainWorkspaceUi([]);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
      unobserve() {}
    },
  );
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Android");
  vi.stubGlobal(
    "matchMedia",
    vi.fn(() => ({
      matches: false,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    })),
  );
  HTMLDialogElement.prototype.showModal = function () {
    this.open = true;
  };
  HTMLDialogElement.prototype.close = function () {
    this.open = false;
  };
  const garden = { id: "garden", name: "Garden", display: "/Documents/Garden" };
  vi.mocked(snapshot).mockResolvedValue({
    ready: true,
    mobile: true,
    known: [garden],
    open: [garden],
    current: garden,
    failures: [],
    error: null,
  });
});

async function pressBack(): Promise<void> {
  expect(onBackButtonPress).toHaveBeenCalledOnce();
  vi.mocked(onBackButtonPress).mock.calls[0]![0]({ canGoBack: false });
  await settleViews();
}
async function openEntry(wrapper: ReturnType<typeof mount>): Promise<void> {
  await wrapper
    .get('button[aria-label="⟦navigation.openNavigation⟧"]')
    .trigger("click");
  await wrapper.get(".workspace-menu").trigger("click");
  await flushPromises();
  await openMenu(wrapper).get('[role="menuitem"]').trigger("click");
  await settleViews();
  expect(wrapper.find(".workspace-entry").exists()).toBe(true);
}

it.each([null, true])(
  "offers usage analytics in the workspace chooser only when configured (%s)",
  async (preference) => {
    const native = vi.mocked(invoke);
    const original = native.getMockImplementation()!;
    native.mockImplementation((command, args) =>
      command === "analytics_preference"
        ? Promise.resolve(preference)
        : original(command, args),
    );
    try {
      vi.mocked(snapshot).mockResolvedValue({
        ready: true,
        mobile: false,
        known: [],
        open: [],
        current: null,
        failures: [],
        error: null,
      });
      const wrapper = mount(App, { attachTo: document.body });
      await settleViews();
      await wrapper.get(".entry-app-menu").trigger("click");
      const menu = openMenu(wrapper);
      const analytics = menu
        .findAll('[role="menuitem"]')
        .find((item) => item.text() === "⟦settings.analytics.title⟧");
      if (preference === null) {
        expect(analytics).toBeUndefined();
        return;
      }
      expect(analytics).toBeDefined();
      await analytics!.trigger("click");
      const dialog = wrapper.get(
        'dialog[aria-labelledby="entry-analytics-title"]',
      );
      const analyticsSwitch = dialog.get<HTMLInputElement>('[role="switch"]');
      const label = dialog.get("label").element;
      expect(label.htmlFor).not.toBe("");
      expect(label.control).toBe(analyticsSwitch.element);
      expect(label.textContent?.trim()).toBe("⟦settings.analytics.share⟧");
      expect(analyticsSwitch.element.checked).toBe(true);
      await dialog.trigger("cancel");
      expect(
        wrapper
          .find('dialog[aria-labelledby="entry-analytics-title"]')
          .exists(),
      ).toBe(false);
      await wrapper.get(".entry-app-menu").trigger("click");
      await openMenu(wrapper)
        .findAll('[role="menuitem"]')
        .find((item) => item.text() === "⟦settings.analytics.title⟧")!
        .trigger("click");
      const reopened = wrapper.get(
        'dialog[aria-labelledby="entry-analytics-title"]',
      );
      await reopened.get("button").trigger("click");
      expect(
        wrapper
          .find('dialog[aria-labelledby="entry-analytics-title"]')
          .exists(),
      ).toBe(false);
    } finally {
      native.mockImplementation(original);
    }
  },
);

async function openRemovalConfirmation(wrapper: ReturnType<typeof mount>) {
  await openEntry(wrapper);
  await wrapper.get(".row-actions").trigger("click");
  await flushPromises();
  await openMenu(wrapper)
    .findAll('[role="menuitem"]')
    .find((item) => item.text() === "⟦workspace.removeFromList⟧")!
    .trigger("click");
  await settleViews();
  const dialog = wrapper.get<HTMLDialogElement>(".removal-dialog");
  expect(dialog.element.open).toBe(true);
  return dialog;
}

function holdWorkspaceAction() {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  let finish!: (changed: boolean) => void;
  let fail!: (error: Error) => void;
  vi.mocked(action).mockReturnValueOnce(
    new Promise((resolve, reject) => {
      finish = resolve;
      fail = reject;
    }),
  );
  return { finish, fail };
}

it("shows an ongoing migration before the startup snapshot can resolve", async () => {
  const initial = await snapshot();
  let finish!: (state: typeof initial) => void;
  vi.mocked(snapshot).mockReturnValue(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  const native = vi.mocked(invoke);
  const original = native.getMockImplementation()!;
  native.mockImplementation((command, args) =>
    command === "workspace_migrating"
      ? Promise.resolve(true)
      : original(command, args),
  );
  try {
    const wrapper = mount(App, { attachTo: document.body });
    await settleViews();
    const status = wrapper.get('.workspace-progress [aria-live="polite"]');
    expect(status.attributes("aria-atomic")).toBe("true");
    expect(status.get(".situate-loading").text()).toBe(
      "⟦workspace.updatingWorkspace⟧",
    );
    expect(status.text()).toContain("⟦workspace.updateDuration⟧");
    expect(wrapper.findAll(".loading-symbol")).toHaveLength(1);
    expect(wrapper.find(".startup [role='status']").exists()).toBe(false);
    expect(wrapper.find("#startup-title").isVisible()).toBe(false);
    migrationEvent(false);
    finish({ ...initial, current: null });
    await settleViews();
    expect(wrapper.find(".workspace-entry").exists()).toBe(true);
    expect(wrapper.text()).not.toContain("⟦workspace.updatingWorkspace⟧");
  } finally {
    native.mockImplementation(original);
  }
});

function migrationEvent(active: boolean) {
  const listener = [...vi.mocked(listen).mock.calls]
    .reverse()
    .find(([event]) => event === "workspace-migration")![1];
  listener({ event: "workspace-migration", id: 1, payload: active });
}

it("replaces opening feedback during migration and clears it on failure", async () => {
  vi.mocked(snapshot).mockResolvedValue({
    ...(await snapshot()),
    current: null,
  });
  const wrapper = mount(App, { attachTo: document.body });
  await settleViews();
  const { fail } = holdWorkspaceAction();
  await wrapper.findAll(".entry-action")[1]!.trigger("click");
  await vi.advanceTimersByTimeAsync(200);
  const progress = wrapper.get(".workspace-progress");
  expect(progress.text()).toBe("⟦workspace.openingWorkspace⟧");
  migrationEvent(true);
  await flushPromises();
  expect(progress.get(".situate-loading").text()).toBe(
    "⟦workspace.updatingWorkspace⟧",
  );
  expect(progress.text()).toContain("⟦workspace.updateDuration⟧");
  migrationEvent(false);
  fail(new Error("native.workspace.migration.failed"));
  await settleViews();
  expect(progress.text()).toBe("");
  expect(wrapper.text()).toContain("⟦native.workspace.migration.failed⟧");
});

it("delays workspace entry feedback and clears it on picker cancellation", async () => {
  vi.mocked(snapshot).mockResolvedValue({
    ...(await snapshot()),
    current: null,
  });
  const wrapper = mount(App, { attachTo: document.body });
  await settleViews();
  const trigger = wrapper.findAll(".entry-action")[1]!;
  const progress = wrapper.get(".workspace-progress");
  const { finish } = holdWorkspaceAction();
  await trigger.trigger("click");
  await vi.advanceTimersByTimeAsync(199);
  expect(progress.text()).toBe("");
  expect(wrapper.get(".workspace-entry").attributes("inert")).toBeDefined();
  await vi.advanceTimersByTimeAsync(1);
  expect(progress.text()).toBe("⟦workspace.openingWorkspace⟧");
  finish(false);
  await flushPromises();
  expect(progress.text()).toBe("");
  expect(wrapper.get(".workspace-entry").attributes("inert")).toBeUndefined();
  expect(document.activeElement).toBe(trigger.element);

  vi.mocked(action).mockResolvedValueOnce(false);
  await trigger.trigger("click");
  await vi.advanceTimersByTimeAsync(250);
  expect(progress.text()).toBe("");
});

it("restores removal confirmation with the error after a slow failure", async () => {
  const wrapper = mount(App, { attachTo: document.body });
  await settleViews();
  const dialog = await openRemovalConfirmation(wrapper);
  const { fail } = holdWorkspaceAction();
  await dialog
    .findAll("button")
    .find((button) => button.text() === "⟦workspace.removeFromList⟧")!
    .trigger("click");
  await vi.advanceTimersByTimeAsync(200);
  expect(dialog.element.open).toBe(false);
  const progress = wrapper.get(".workspace-progress");
  expect(progress.text()).toBe("⟦workspace.removingFromList⟧");
  fail(new Error("native.workspace.registry.saveFailed"));
  await flushPromises();
  expect(progress.text()).toBe("");
  expect(dialog.element.open).toBe(true);
  expect(dialog.get('[role="alert"]').text()).toBe(
    "⟦native.workspace.registry.saveFailed⟧",
  );
  await dialog.trigger("cancel");
  expect(document.activeElement).toBe(wrapper.get(".row-actions").element);
});

it.each([false, true])(
  "shows one restore dialog and keeps the remaining view usable (restored: %s)",
  async (restored) => {
    const initial = await snapshot();
    const first = { id: "one", name: "One", display: "/One" };
    const second = { id: "two", name: "Two", display: "/Two" };
    const current = {
      ...initial,
      known: [...initial.known, first, second],
      current: restored ? initial.current : null,
      open: restored ? initial.open : [],
    };
    vi.mocked(snapshot)
      .mockResolvedValue(current)
      .mockResolvedValueOnce({
        ...current,
        failures: [
          { location: first, message: "native.workspace.migration.failed" },
          { location: second, message: "native.workspace.folder.notWorkspace" },
        ],
      });
    const wrapper = mount(App, { attachTo: document.body });
    await settleViews();
    expect(snapshot).toHaveBeenLastCalledWith({ takeFailures: true });
    expect(wrapper.findAll("dialog.error-dialog[open]")).toHaveLength(1);
    const dialog = wrapper.get("dialog.error-dialog");
    expect(dialog.text()).toContain("One");
    expect(dialog.text()).toContain("⟦native.workspace.migration.failed⟧");
    expect(dialog.text()).toContain("Two");
    expect(dialog.text()).toContain("⟦native.workspace.folder.notWorkspace⟧");
    expect(dialog.findAll("button")).toHaveLength(1);
    await dialog.get("button").trigger("click");
    const changed = vi
      .mocked(listen)
      .mock.calls.find(([event]) => event === "workspaces-changed")![1];
    changed({ event: "workspaces-changed", id: 1, payload: null });
    await settleViews();
    expect(
      wrapper.find(restored ? ".app-shell" : ".workspace-entry").exists(),
    ).toBe(true);
    expect(
      wrapper
        .find("dialog[open], .workspace-notice, .restore-failures")
        .exists(),
    ).toBe(false);
    if (!restored)
      expect(wrapper.get(".workspace-entry").text()).toContain("One");
  },
);

it("warns when the next startup may retry a failed restore", async () => {
  const initial = await snapshot();
  vi.mocked(snapshot).mockResolvedValueOnce({
    ...initial,
    current: null,
    open: [],
    failures: [
      {
        location: initial.known[0]!,
        message: "native.workspace.migration.failed",
      },
    ],
    restoreSaveError: "native.workspace.registry.saveFailed",
  });
  const wrapper = mount(App, { attachTo: document.body });
  await settleViews();
  const dialog = wrapper.get("dialog.error-dialog[open]");
  expect(dialog.text()).toContain("⟦native.workspace.migration.failed⟧");
  expect(dialog.text()).toContain("⟦native.workspace.registry.saveFailed⟧");
  expect(dialog.text()).toContain("⟦workspace.restoreMayRepeat⟧");
  await dialog.trigger("cancel");
  expect(wrapper.find("dialog[open]").exists()).toBe(false);
  expect(wrapper.find(".workspace-select").exists()).toBe(true);
});

it("reports a rejected window close without offering workspace opening actions", async () => {
  const wrapper = mount(App, { attachTo: document.body });
  await settleViews();
  const event = "workspace-close-failed";
  const listener = vi
    .mocked(listen)
    .mock.calls.find(([name]) => name === event)![1];
  listener({ event, id: 1, payload: "native.workspace.registry.saveFailed" });
  await settleViews();
  const dialog = wrapper.get("dialog.error-dialog[open]");
  expect(dialog.text()).toContain("⟦native.workspace.registry.saveFailed⟧");
  expect(dialog.text()).not.toContain("⟦workspace.couldntOpenTheWorkspace⟧");
  await dialog.trigger("cancel");
  expect(wrapper.find("dialog[open]").exists()).toBe(false);
  expect(wrapper.find(".app-shell").exists()).toBe(true);
});

it("keeps the original opening error and retry available when showing the folder fails", async () => {
  const snapshotBefore = await snapshot();
  const garden = snapshotBefore.known[0]!;
  const entry = { ...snapshotBefore, mobile: false, current: null, open: [] };
  vi.mocked(snapshot)
    .mockResolvedValue(entry)
    .mockResolvedValueOnce({
      ...entry,
      failures: [{ location: garden, message: "native.workspace.open.inUse" }],
    });
  vi.mocked(action)
    .mockReset()
    .mockRejectedValueOnce("native.workspace.open.showFolderFailed")
    .mockResolvedValueOnce(true)
    .mockResolvedValueOnce(true);
  const wrapper = mount(App, { attachTo: document.body });
  await settleViews();
  const dialog = wrapper.get("dialog.error-dialog[open]");
  const click = async (label: string) => {
    await dialog
      .findAll("button")
      .find((button) => button.text() === label)!
      .trigger("click");
    await settleViews();
  };
  expect(dialog.text()).toContain(garden.display);
  await click("⟦workspace.showFolder⟧");
  expect(action).toHaveBeenLastCalledWith(
    "showFolder",
    garden.id,
    undefined,
    undefined,
  );
  expect(dialog.text()).toContain("⟦native.workspace.open.inUse⟧");
  expect(dialog.text()).toContain("⟦native.workspace.open.showFolderFailed⟧");
  await click("⟦workspace.showFolder⟧");
  expect(dialog.text()).not.toContain(
    "⟦native.workspace.open.showFolderFailed⟧",
  );
  expect(dialog.text()).toContain("⟦native.workspace.open.inUse⟧");
  await click("⟦navigation.retry⟧");
  expect(action).toHaveBeenLastCalledWith(
    "open",
    garden.id,
    undefined,
    undefined,
  );
  expect(wrapper.find("dialog.error-dialog[open]").exists()).toBe(false);
});

it("distinguishes restoring workspace access from opening a workspace", async () => {
  const initial = await snapshot();
  const entry = { ...initial, current: null, open: [] };
  vi.mocked(snapshot)
    .mockResolvedValue(entry)
    .mockResolvedValueOnce({
      ...entry,
      failures: [
        {
          location: initial.known[0]!,
          message: "native.provider.access.grantAgain",
        },
      ],
    });
  const wrapper = mount(App, { attachTo: document.body });
  await settleViews();
  const grant = wrapper
    .get("dialog.error-dialog[open]")
    .findAll("button")
    .find((button) => button.text() === "⟦workspace.grantAccess⟧")!;
  const { finish } = holdWorkspaceAction();
  await grant.trigger("click");
  await vi.advanceTimersByTimeAsync(200);
  expect(wrapper.get(".workspace-progress").text()).toBe(
    "⟦workspace.restoringAccess⟧",
  );
  finish(false);
  await flushPromises();
  expect(wrapper.get(".workspace-progress").text()).toBe("");
  expect(action).toHaveBeenLastCalledWith(
    "regrant",
    "garden",
    undefined,
    undefined,
  );
  expect(wrapper.find("dialog[open]").exists()).toBe(false);
  expect(wrapper.find(".workspace-entry").exists()).toBe(true);
});

it.each([false, true])(
  "allows another opening attempt after dismissal (mobile: %s)",
  async (mobile) => {
    const empty = {
      ready: true,
      mobile,
      known: [],
      open: [],
      current: null,
      failures: [],
      error: null,
    };
    vi.mocked(snapshot).mockResolvedValue(empty);
    vi.mocked(action)
      .mockReset()
      .mockRejectedValue(new Error("native.workspace.migration.cleanupFailed"));
    const wrapper = mount(App, { attachTo: document.body });
    await settleViews();
    const trigger = wrapper.findAll(".entry-action")[1]!;
    (trigger.element as HTMLButtonElement).focus();
    await trigger.trigger("click");
    await settleViews();
    const openingDialog = () =>
      wrapper
        .findAll<HTMLDialogElement>("dialog")
        .find((item) =>
          item.text().includes("⟦workspace.couldntOpenTheWorkspace⟧"),
        )!;
    let dialog = openingDialog();
    expect(dialog.element.open).toBe(true);
    expect(
      dialog.get(`[id="${dialog.attributes("aria-describedby")}"]`).text(),
    ).toBe("⟦native.workspace.migration.cleanupFailed⟧");
    expect(wrapper.find(".entry-error").exists()).toBe(false);
    expect(wrapper.find(".app-shell").exists()).toBe(false);
    await dialog.trigger("cancel");
    await settleViews();
    expect(dialog.element.open).toBe(false);
    expect(document.activeElement).toBe(trigger.element);
    expect(wrapper.text()).not.toContain("⟦workspace.reviewError⟧");
    expect(wrapper.find(".entry-error").exists()).toBe(false);
    expect(action).toHaveBeenCalledTimes(1);
    await trigger.trigger("click");
    await settleViews();
    expect(action).toHaveBeenCalledTimes(2);
    dialog = openingDialog();
    expect(dialog.element.open).toBe(true);
    expect(dialog.findAll("button").map((button) => button.text())).toEqual([
      "⟦errorRecovery.dismiss⟧",
      "⟦navigation.retry⟧",
    ]);
    const garden = {
      id: "garden",
      name: "Garden",
      display: "/Documents/Garden",
    };
    vi.mocked(action).mockResolvedValueOnce(true);
    vi.mocked(snapshot).mockResolvedValueOnce({
      ...empty,
      known: [garden],
      open: [garden],
      current: garden,
    });
    await dialog.findAll("button")[1]!.trigger("click");
    await settleViews();
    expect(action).toHaveBeenLastCalledWith(
      "pick",
      undefined,
      undefined,
      undefined,
    );
    expect(wrapper.find(".workspace-entry").exists()).toBe(false);
    expect(wrapper.find("dialog[open]").exists()).toBe(false);
  },
);

it("binds the description and native file changes to the open workspace", async () => {
  const initial = await snapshot();
  const path = ".situate-context-37eefda8-07a1-4ab9-a59c-101796c0d0dd.md";
  vi.mocked(snapshot).mockResolvedValue({
    ...initial,
    mobile: false,
    workspaceContextPath: path,
  });
  mount(App, { attachTo: document.body });
  await settleViews();
  const session = workspaceSession("garden");
  expect(session.aboutPath).toBe(path);
  const event = "workspace-content-changed";
  const changed = vi
    .mocked(listen)
    .mock.calls.find(([name]) => name === event)![1];
  changed({ event, id: 1, payload: "closed" });
  expect(retainedWorkspaces().some(({ id }) => id === "closed")).toBe(false);
  expect(session.contentRevision).toBe(0);
  changed({ event, id: 2, payload: "garden" });
  expect(session.contentRevision).toBe(1);
});

function updateEvent(event: string, payload: string) {
  const listener = vi
    .mocked(listen)
    .mock.calls.find(([name]) => name === event)![1];
  listener({ event, id: 1, payload });
}

it("withdraws restart readiness while a retained file is dirty or has a save error", async () => {
  vi.mocked(snapshot).mockResolvedValue({
    ...(await snapshot()),
    mobile: false,
  });
  mount(App, { attachTo: document.body });
  await settleViews();
  const session = workspaceSession("garden");
  const path = "notes.md";
  session.files[path] = {
    path,
    text: "draft",
    base: null,
    document: null,
    dirty: true,
    generation: 1,
    saving: false,
    recovery: "memory",
    error: null,
    outcome: null,
  };
  try {
    updates.supported = true;
    await flushPromises();
    const file = session.files[path];
    file.dirty = false;
    file.error = new Error("save failed");
    file.error = null;
    const reports = vi
      .mocked(invoke)
      .mock.calls.filter(([name]) => name === "updates_window_activity");
    expect(reports.map(([, args]) => args)).toEqual([
      { idle: false },
      { idle: true },
      { idle: false },
      { idle: true },
    ]);
    updateEvent("updates-quit-probe", "quit");
    expect(invoke).toHaveBeenCalledWith("updates_quit_ready", {
      token: "quit",
      ready: true,
    });
  } finally {
    updates.supported = false;
  }
});

it("presents the restart panel before acknowledging the host and never acknowledges after unmount", async () => {
  const wrapper = mount(App, { attachTo: document.body });
  await settleViews();
  vi.useFakeTimers({
    toFake: ["requestAnimationFrame", "cancelAnimationFrame"],
  });
  updateEvent("updates-restarting", "restart");
  await flushPromises();
  const panel = wrapper.get('.workspace-progress [aria-live="polite"]');
  expect(panel.get(".situate-loading").text()).toBe("⟦updates.restarting⟧");
  expect(panel.get("p").text()).toBe("⟦updates.restartingDetail⟧");
  expect(wrapper.findAll(".loading-symbol")).toHaveLength(1);
  vi.advanceTimersToNextFrame();
  expect(invoke).not.toHaveBeenCalledWith(
    "updates_restart_presented",
    expect.anything(),
  );
  vi.advanceTimersToNextFrame();
  expect(invoke).toHaveBeenCalledWith("updates_restart_presented", {
    token: "restart",
  });
  updateEvent("updates-restarting", "late");
  wrapper.unmount();
  vi.advanceTimersToNextFrame();
  vi.advanceTimersToNextFrame();
  expect(invoke).not.toHaveBeenCalledWith("updates_restart_presented", {
    token: "late",
  });
});

it("routes update preparation and cancellation through the shared lifecycle and removes its listeners", async () => {
  const prepare = vi
    .spyOn(LifecycleCoordinator.prototype, "prepareUpdate")
    .mockResolvedValue();
  const cancel = vi
    .spyOn(LifecycleCoordinator.prototype, "cancelUpdate")
    .mockImplementation(() => {});
  const wrapper = mount(App, { attachTo: document.body });
  await settleViews();
  for (const [name, spy] of [
    ["updates-prepare-requested", prepare],
    ["updates-preparation-cancelled", cancel],
  ] as const) {
    const index = vi
      .mocked(listen)
      .mock.calls.findIndex(([event]) => event === name);
    expect(index).toBeGreaterThanOrEqual(0);
    const callback = vi.mocked(listen).mock.calls[index]![1];
    callback({ event: name, id: index, payload: "update-token" });
    await flushPromises();
    expect(spy).toHaveBeenCalledWith("update-token");
  }
  const listenerStops = await Promise.all(
    vi
      .mocked(listen)
      .mock.results.filter((_, index) =>
        [
          "updates-prepare-requested",
          "updates-preparation-cancelled",
          "updates-restarting",
        ].includes(vi.mocked(listen).mock.calls[index]![0]),
      )
      .map((result) => result.value),
  );
  wrapper.unmount();
  for (const stop of listenerStops) expect(stop).toHaveBeenCalled();
});

it.each(["navigation", "control", "dialog"] as const)(
  "finale focus handoff respects %s focus ownership",
  async (owner) => {
    const initial = await snapshot();
    vi.mocked(snapshot).mockResolvedValue({ ...initial, onboarding: true });
    vi.mocked(action).mockImplementation(async () => {
      vi.mocked(snapshot).mockResolvedValue({ ...initial, onboarding: false });
      return true;
    });
    vi.spyOn(
      await import("./ai/chat"),
      "refreshWorkspaceChats",
    ).mockResolvedValue();
    const dialog = document.createElement("dialog");
    const control = document.createElement("button");
    dialog.append(control);
    if (owner === "dialog") document.body.append(dialog);
    else document.body.append(control);
    const focusNavigation = vi.fn(() => {
      const shell = document.querySelector<HTMLElement>(".handoff-shell")!;
      expect(shell.style.display).not.toBe("none");
      expect(shell.hasAttribute("inert")).toBe(false);
      shell.querySelector<HTMLButtonElement>("button")!.focus();
    });
    const wrapper = mount(App, {
      attachTo: document.body,
      global: {
        stubs: {
          OnboardingHost: defineComponent({
            emits: ["enter"],
            setup(_, { emit }) {
              return () =>
                h(
                  "button",
                  {
                    onClick: () =>
                      emit(
                        "enter",
                        {
                          ...newOnboardingRecord(),
                          step: "complete",
                          instructionRevision: "instructions-1",
                        },
                        true,
                      ),
                  },
                  "Enter",
                );
            },
          }),
          AppShell: defineComponent({
            props: { inert: Boolean },
            setup(props, { expose }) {
              expose({ focusNavigation });
              onUpdated(() => {
                if (props.inert) return;
                if (owner === "dialog") dialog.open = true;
                else if (owner === "control") control.focus();
              });
              return () =>
                h(
                  "div",
                  {
                    class: "handoff-shell",
                    inert: props.inert ? "" : undefined,
                  },
                  [h("button", "Navigation")],
                );
            },
          }),
          SetupFinale: defineComponent({
            emits: ["finished"],
            setup(_, { emit }) {
              onMounted(() => emit("finished"));
              return () => h("div", { class: "handoff-finale" });
            },
          }),
        },
      },
    });
    await settleViews();
    await wrapper.get("button").trigger("click");
    await settleViews();
    expect(wrapper.find(".handoff-finale").exists()).toBe(false);
    if (owner === "navigation") {
      expect(focusNavigation).toHaveBeenCalledOnce();
      expect(document.activeElement).toBe(
        wrapper.get(".handoff-shell button").element,
      );
    } else {
      expect(focusNavigation).not.toHaveBeenCalled();
      if (owner === "control") expect(document.activeElement).toBe(control);
      else expect(dialog.open).toBe(true);
    }
  },
);

describe("onboarding handoff", () => {
  it.each(["early", "skip", "replaced-rejected", "replaced-resolved"] as const)(
    "handles development dispatch completion after %s finale dismissal",
    async (outcome) => {
      const record = {
        ...newOnboardingRecord(),
        step: "complete" as const,
        entered: true,
        instructionRevision: "instructions-1",
      };
      const initial = await snapshot();
      vi.mocked(snapshot).mockResolvedValue({ ...initial, onboarding: true });
      vi.mocked(action).mockImplementation(async () => {
        vi.mocked(snapshot).mockResolvedValue({
          ...initial,
          onboarding: false,
        });
        return true;
      });
      vi.spyOn(
        await import("./ai/chat"),
        "refreshWorkspaceChats",
      ).mockResolvedValue();
      let release!: () => void;
      const pending = new Promise<void>((resolve) => {
        release = resolve;
      });
      const dispatch = vi
        .spyOn(await import("./onboarding/agent"), "startSetupDevelopments")
        .mockImplementation(async () => {
          await pending;
          if (outcome === "replaced-resolved")
            return [new Error("layoutHost.viewUnavailable")];
          throw new Error("layoutHost.viewUnavailable");
        });
      const wrapper = mount(App, {
        attachTo: document.body,
        global: {
          stubs: {
            OnboardingHost: defineComponent({
              emits: ["enter"],
              setup(_, { emit }) {
                return () =>
                  h(
                    "button",
                    {
                      class: "enter",
                      onClick: () => emit("enter", record, true),
                    },
                    "Enter",
                  );
              },
            }),
            AppShell: defineComponent({
              props: { inert: Boolean },
              setup(props, { expose }) {
                expose({ focusNavigation: vi.fn() });
                return () =>
                  h(
                    "div",
                    {
                      class: "handoff-shell",
                      inert: props.inert ? "" : undefined,
                    },
                    "Workspace",
                  );
              },
            }),
            SetupFinale: defineComponent({
              emits: ["finished"],
              setup(_, { emit }) {
                onMounted(() => {
                  if (outcome === "early") emit("finished");
                });
                return () =>
                  h(
                    "button",
                    {
                      class: "handoff-skip",
                      onClick: () => {
                        emit("finished");
                        emit("finished");
                      },
                    },
                    "Skip",
                  );
              },
            }),
          },
        },
      });
      try {
        await settleViews();
        await wrapper.get(".enter").trigger("click");
        await settleViews();
        if (outcome !== "early")
          await wrapper.get(".handoff-skip").trigger("click");
        await settleViews();
        expect(wrapper.find(".handoff-skip").exists()).toBe(false);
        expect(
          wrapper.get(".handoff-shell").attributes("inert"),
        ).toBeUndefined();
        expect(dispatch).toHaveBeenCalledOnce();
        if (outcome.startsWith("replaced")) {
          const other = {
            id: "other",
            name: "Other",
            display: "/Documents/Other",
          };
          vi.mocked(snapshot).mockResolvedValue({
            ...initial,
            current: other,
            open: [other],
          });
          const callback = vi
            .mocked(listen)
            .mock.calls.find(([event]) => event === "workspaces-changed")![1];
          callback({ event: "workspaces-changed", id: 1, payload: undefined });
          await settleViews();
        }
      } finally {
        release();
        await settleViews();
      }
      expect(dispatch).toHaveBeenCalledOnce();
      if (outcome.startsWith("replaced")) {
        expect(wrapper.find(".workspace-notice").exists()).toBe(false);
      } else {
        const notice = wrapper.get(".workspace-notice");
        expect(notice.text()).toContain("⟦chat.developmentUnavailable⟧");
        const { onboardingSession } = await import("./onboarding/session");
        const session = onboardingSession("garden");
        session.state.record = record;
        vi.spyOn(session, "retry").mockResolvedValue();
        dispatch.mockResolvedValue([]);
        await notice.get("button").trigger("click");
        await settleViews();
        expect(dispatch).toHaveBeenCalledTimes(2);
        expect(wrapper.find(".workspace-notice").exists()).toBe(false);
      }
    },
  );

  it.each([
    ["snapshot", false],
    ["refresh", false],
    ["open", false],
    ["flush", false],
    ["open", true],
    ["flush", true],
    ["navigation", false],
  ] as const)(
    "hands off to the workspace with %s pending (failure: %s)",
    async (stage, fails) => {
      const startDevelopments = vi
        .spyOn(await import("./onboarding/agent"), "startSetupDevelopments")
        .mockResolvedValue([]);
      const initial = await snapshot();
      vi.mocked(snapshot).mockResolvedValue({ ...initial, onboarding: true });
      let release!: () => void;
      const pending = new Promise<void>((resolve) => {
        release = resolve;
      });
      vi.mocked(action).mockImplementation(async () => {
        const entered = { ...initial, onboarding: false };
        vi.mocked(snapshot).mockResolvedValue(entered);
        if (stage === "snapshot") {
          vi.mocked(snapshot)
            .mockImplementationOnce(async () => {
              await Promise.resolve();
              const listener = vi
                .mocked(listen)
                .mock.calls.find(
                  ([event]) => event === "workspaces-changed",
                )![1];
              listener({ event: "workspaces-changed", id: 1, payload: null });
              return entered;
            })
            .mockImplementationOnce(async () => {
              await pending;
              return entered;
            });
        }
        return true;
      });
      const refresh = vi
        .spyOn(await import("./ai/chat"), "refreshWorkspaceChats")
        .mockImplementation(async () => {
          if (stage === "refresh" || stage === "navigation") await pending;
        });
      const { workspaceUi } = await import("./layout/runtime");
      const ui = workspaceUi("garden");
      const openConversation = ui.coordinator.open;
      const open = vi
        .spyOn(ui.coordinator, "open")
        .mockImplementation(async (...args) => {
          if (stage === "open") {
            await pending;
            if (fails) throw new Error("layoutHost.viewUnavailable");
          }
          return openConversation(...args);
        });
      const flush = vi
        .spyOn(ui.session, "flush")
        .mockImplementation(async () => {
          if (stage === "flush") {
            await pending;
            if (fails) throw new Error("native.layout.storage.failed");
          }
        });
      const wrapper = mount(App, {
        attachTo: document.body,
        global: {
          stubs: {
            OnboardingHost: defineComponent({
              emits: ["enter"],
              setup(_, { emit }) {
                return () =>
                  h(
                    "button",
                    {
                      onClick: () =>
                        emit(
                          "enter",
                          {
                            ...newOnboardingRecord(),
                            step: "complete",
                            entered: true,
                            instructionRevision: "instructions-1",
                            conversationId: "setup-chat",
                          },
                          true,
                        ),
                    },
                    "Enter",
                  );
              },
            }),
            AppShell: defineComponent({
              props: { inert: Boolean },
              setup(props, { expose }) {
                expose({ focusNavigation: vi.fn() });
                return () =>
                  h(
                    "div",
                    {
                      class: "handoff-shell",
                      inert: props.inert ? "" : undefined,
                    },
                    [h("button", "Navigation")],
                  );
              },
            }),
            SetupFinale: defineComponent({
              props: { ready: Boolean },
              emits: ["finished"],
              setup(props, { emit }) {
                return () =>
                  h(
                    "button",
                    {
                      class: "handoff-skip",
                      "data-ready": props.ready,
                      onClick: () => emit("finished"),
                    },
                    "Skip",
                  );
              },
            }),
          },
        },
      });
      try {
        await settleViews();
        await wrapper.get("button").trigger("click");
        await settleViews();
        if (stage === "snapshot") {
          expect(wrapper.find(".handoff-shell").exists()).toBe(false);
          expect(wrapper.get(".handoff-skip").attributes("data-ready")).toBe(
            "false",
          );
          release();
          await settleViews();
        }
        expect(wrapper.get(".handoff-skip").attributes("data-ready")).toBe(
          "true",
        );
        await wrapper.get(".handoff-skip").trigger("click");
        await settleViews();
        expect(wrapper.find(".handoff-skip").exists()).toBe(false);
        expect(
          wrapper.get(".handoff-shell").attributes("inert"),
        ).toBeUndefined();
        expect(wrapper.get(".handoff-shell").isVisible()).toBe(true);
        expect(action).toHaveBeenCalledExactlyOnceWith(
          "ai-setup-done",
          undefined,
          undefined,
          undefined,
        );
        if (stage === "navigation")
          ui.coordinator.dispatch({
            type: "open",
            target: { kind: "view", viewId: "files" },
          });
      } finally {
        release();
        await settleViews();
      }
      expect(refresh).toHaveBeenCalledOnce();
      if (stage === "navigation") {
        expect(open).not.toHaveBeenCalled();
        expect(flush).not.toHaveBeenCalled();
        expect(wrapper.find(".workspace-notice").exists()).toBe(false);
      } else {
        expect(open).toHaveBeenCalledOnce();
        if (stage !== "open" || !fails) expect(flush).toHaveBeenCalledOnce();
      }
      if (stage === "snapshot")
        expect(
          ui.session.state.document?.layout.tabs[0]?.panes[0]?.navigation.entries.at(
            -1,
          )?.target,
        ).toEqual({ kind: "conversation", conversationId: "setup-chat" });
      if (fails) {
        expect(wrapper.get(".workspace-notice").text()).toContain(
          stage === "open"
            ? "⟦layoutHost.viewUnavailable⟧"
            : "⟦native.layout.storage.failed⟧",
        );
        expect(wrapper.find(".handoff-shell").exists()).toBe(true);
        open.mockImplementation(openConversation);
        ui.coordinator.dispatch({
          type: "open",
          target: { kind: "view", viewId: "files" },
        });
        await ui.coordinator.open({
          kind: "conversation",
          conversationId: "setup-chat",
        });
        expect(await open.mock.results[1]!.value).toBe(true);
      }
      expect(wrapper.find(".handoff-skip").exists()).toBe(false);
      expect(action).toHaveBeenCalledTimes(1);
      expect(startDevelopments).toHaveBeenCalledOnce();
    },
  );
});

describe("synchronization during workspace closure", () => {
  const scope = "garden";
  const request = "workspace-sync-runtime-close-requested";
  const changed = "workspace-sync-runtime-changed";

  async function desktop() {
    const current = await snapshot();
    vi.mocked(snapshot).mockResolvedValue({ ...current, mobile: false });
    vi.mocked(action).mockResolvedValue(true);
    const wrapper = mount(App, { attachTo: document.body });
    await settleViews();
    return wrapper;
  }

  async function notify(event: string, payload: unknown) {
    const handlers = vi
      .mocked(listen)
      .mock.calls.filter(([key]) => key === event);
    expect(handlers.length).toBeGreaterThan(0);
    for (const [, handler] of handlers) handler({ event, id: 1, payload });
    await settleViews();
  }

  it("keeps unavailable status local to its window and skips the check only on explicit close", async () => {
    const wrapper = await desktop();
    await notify(request, { scope: "another", status: null });
    expect(wrapper.text()).not.toContain("⟦syncClose.checkUnavailable⟧");
    await notify(request, { scope, status: null });
    expect(wrapper.text()).toContain("⟦syncClose.checkUnavailable⟧");
    const choose = (key: string) =>
      wrapper
        .findAll("button")
        .find((button) => button.text() === `⟦syncClose.${key}⟧`)!
        .trigger("click");
    await choose("keepOpen");
    await settleViews();
    expect(action).not.toHaveBeenCalled();
    await notify(request, { scope, status: null });
    await choose("closeNow");
    await settleViews();
    expect(action).toHaveBeenCalledExactlyOnceWith(
      "close",
      scope,
      undefined,
      undefined,
      true,
    );
  });

  it("waits for the requested exchange rather than an older successful check", async () => {
    const wrapper = await desktop();
    const status = {
      bindingId: "copy",
      phase: "pending",
      checkId: 3,
      knownPending: true,
      lastIntegratedAt: null,
    };
    const original = vi.mocked(invoke).getMockImplementation()!;
    let current: import("./synchronization/exchange-status").ExchangeStatus = {
      ...status,
      phase: "checking",
      checkId: 4,
    };
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === "workspace_sync_setup")
        return { kind: "status", status: "linked" };
      if (command === "workspace_sync_runtime")
        return { scope, status: current };
      return original(command, args);
    });
    try {
      await notify(request, { scope, status });
      expect(invoke).toHaveBeenCalledWith("workspace_sync_runtime", {
        scope,
        request: { action: "syncNow" },
      });
      const done = {
        ...status,
        phase: "quiet",
        knownPending: false,
        lastIntegratedAt: 1234,
      };
      await notify(changed, { scope, status: done });
      expect(wrapper.text()).toContain("⟦syncClose.checking⟧");
      expect(action).not.toHaveBeenCalled();
      current = { ...done, phase: "quiet", checkId: 4 };
      await notify(changed, { scope, status: current });
      expect(action).toHaveBeenCalledExactlyOnceWith("close", scope, undefined);
    } finally {
      vi.mocked(invoke).mockImplementation(original);
    }
  });

  it("updates an initial upload and closes only after publication of this workspace", async () => {
    const wrapper = await desktop();
    await notify("workspace-sync-close-requested", {
      scope,
      transfer: { state: "working", progress: null },
    });
    expect(wrapper.text()).toContain("⟦syncClose.uploading⟧");
    await notify("workspace-sync-transfer", {
      scope,
      transfer: { state: "attention", progress: null, capacity: true },
    });
    expect(wrapper.text()).toContain("⟦syncClose.capacity⟧");
    await notify("workspace-sync-published", "another");
    expect(action).not.toHaveBeenCalled();
    await notify("workspace-sync-published", scope);
    expect(action).toHaveBeenCalledExactlyOnceWith("close", scope, undefined);
  });
});

describe("workspace navigation", () => {
  it("opens files in an external iOS workspace without loading chat or setup data", async () => {
    const folder = { id: "ios:/Garden", name: "Garden", display: "/Garden" };
    vi.mocked(snapshot).mockResolvedValue({
      ready: true,
      mobile: true,
      known: [folder],
      open: [folder],
      current: folder,
      failures: [],
      error: null,
    });
    const wrapper = mount(App, { attachTo: document.body });
    await settleViews();
    const commands = vi.mocked(invoke).mock.calls.map(([command]) => command);
    expect(commands).not.toContain("onboarding_load");
    expect(commands).not.toContain("ai_conversations");
    expect(commands).not.toContain("ai_conversations_activity");
    expect(wrapper.find(".new-conversation").exists()).toBe(false);
    await wrapper.get(".all-views").trigger("click");
    await wrapper
      .findAll(".choose-view")
      .find((button) => button.text() === "⟦navigation.files⟧")!
      .trigger("click");
    await settleViews();
    expect(filesRequest).toHaveBeenCalledWith(
      expect.objectContaining({ operation: "snapshot" }),
    );
  });

  it("retains navigation focus when the workspace layout finishes loading", async () => {
    let loaded!: () => void;
    const pending = new Promise<void>((resolve) => {
      loaded = resolve;
    });
    const implementation = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === "layout_load") await pending;
      return implementation(command, args);
    });
    const wrapper = mount(App, { attachTo: document.body });
    await settleViews();
    const opening = wrapper.get<HTMLButtonElement>(
      ".layout-recovery-header .open-navigation",
    );
    opening.element.focus();
    loaded();
    await settleViews();
    expect(wrapper.find(".layout-recovery-header").exists()).toBe(false);
    expect(document.activeElement).toBe(
      wrapper.get(".open-navigation").element,
    );
  });
  it("routes desktop entry closure to the owning window without accessing its files", async () => {
    const garden = {
      id: "remote-garden",
      name: "Garden",
      display: "/Documents/Garden",
    };
    vi.mocked(snapshot).mockResolvedValue({
      ready: true,
      mobile: false,
      known: [garden],
      open: [garden],
      current: null,
      failures: [],
      error: null,
    });
    vi.mocked(action).mockResolvedValue(true);
    const wrapper = mount(App, { attachTo: document.body });
    await settleViews();
    await wrapper.get(".row-actions").trigger("click");
    await flushPromises();
    await openMenu(wrapper)
      .findAll('[role="menuitem"]')
      .find((button) => button.text() === "⟦workspace.closeWorkspace⟧")!
      .trigger("click");
    await settleViews();
    expect(action).toHaveBeenCalledExactlyOnceWith(
      "close",
      garden.id,
      undefined,
      undefined,
    );
    expect(filesRequest).not.toHaveBeenCalled();
    expect(
      vi
        .mocked(invoke)
        .mock.calls.some(
          ([command]) => command === "layout_load" || command === "layout_save",
        ),
    ).toBe(false);
    expect(wrapper.get(".workspace-row").text()).toContain("Garden");
    expect(wrapper.get(".workspace-state").text()).toBe(
      "⟦workspace.openBringToFront⟧",
    );
  });

  it("flushes and detaches files before closing its own workspace", async () => {
    vi.mocked(action).mockResolvedValue(true);
    const wrapper = mount(App, { attachTo: document.body });
    await settleViews();
    await wrapper
      .get('button[aria-label="⟦navigation.openNavigation⟧"]')
      .trigger("click");
    await wrapper.get(".workspace-menu").trigger("click");
    await flushPromises();
    await openMenu(wrapper)
      .findAll('[role="menuitem"]')
      .find((button) => button.text() === "⟦workspace.closeWorkspace⟧")!
      .trigger("click");
    await settleViews();
    expect(
      vi.mocked(filesRequest).mock.calls.map(([request]) => request.operation),
    ).toEqual(["snapshot", "detach"]);
    expect(action).toHaveBeenCalledExactlyOnceWith(
      "close",
      "garden",
      undefined,
    );
  });

  it("retains its file session when the host defers closure for AI confirmation", async () => {
    vi.mocked(action).mockResolvedValueOnce(false);
    const wrapper = mount(App, { attachTo: document.body });
    await settleViews();
    const retained = workspaceSession("garden");
    await wrapper
      .get('button[aria-label="⟦navigation.openNavigation⟧"]')
      .trigger("click");
    await wrapper.get(".workspace-menu").trigger("click");
    await flushPromises();
    await openMenu(wrapper)
      .findAll('[role="menuitem"]')
      .find((button) => button.text() === "⟦workspace.closeWorkspace⟧")!
      .trigger("click");
    await settleViews();
    expect(action).toHaveBeenCalledExactlyOnceWith(
      "close",
      "garden",
      undefined,
    );
    expect(workspaceSession("garden")).toBe(retained);
    expect(retained.closing).toBe(false);
    expect(retained.snapshot?.writable).toBe(true);
  });

  it("resumes its file session when closing fails to persist the workspace registry", async () => {
    vi.mocked(action).mockRejectedValueOnce(
      new Error("native.workspace.registry.saveFailed"),
    );
    const wrapper = mount(App, { attachTo: document.body });
    await settleViews();
    await wrapper
      .get('button[aria-label="⟦navigation.openNavigation⟧"]')
      .trigger("click");
    await wrapper.get(".workspace-menu").trigger("click");
    await flushPromises();
    await openMenu(wrapper)
      .findAll('[role="menuitem"]')
      .find((button) => button.text() === "⟦workspace.closeWorkspace⟧")!
      .trigger("click");
    await settleViews();
    expect(workspaceSession("garden").closing).toBe(false);
    expect(workspaceSession("garden").snapshot?.writable).toBe(true);
    expect(wrapper.get(".workspace-notice").text()).toContain(
      "⟦native.workspace.registry.saveFailed⟧",
    );
    expect(wrapper.find(".app-shell").exists()).toBe(true);
  });

  it.each([false, true])(
    "uses open sessions rather than known listings (mobile: %s)",
    async (mobile) => {
      const current = {
        id: "current",
        name: "Current notes",
        display: "/Documents/Current notes",
      };
      const other = {
        id: "other",
        name: "Other notes",
        display: "/Documents/Other notes",
      };
      const closed = {
        id: "closed",
        name: "Closed notes",
        display: "/Documents/Closed notes",
      };
      const state = {
        ready: true,
        mobile,
        known: [current, closed],
        open: [current, other],
        current,
        failures: [],
        error: null,
      };
      vi.mocked(snapshot).mockResolvedValue(state);
      const wrapper = mount(App, { attachTo: document.body });
      await settleViews();
      await wrapper
        .get('button[aria-label="⟦navigation.openNavigation⟧"]')
        .trigger("click");
      await wrapper.get(".workspace-menu").trigger("click");
      await flushPromises();
      const menu = openMenu(wrapper);
      expect(menu.text()).not.toContain("Closed notes");
      expect(menu.get('[aria-current="true"]').text()).toBe(
        `Current notes${mobile ? "⟦navigation.currentWorkspace⟧" : "⟦navigation.thisWindow⟧"}`,
      );
      vi.mocked(snapshot).mockResolvedValue({
        ...state,
        current: mobile ? other : current,
      });
      await menu
        .findAll('[role="menuitem"]')
        .find((item) => item.text().startsWith("Other notes"))!
        .trigger("click");
      await settleViews();
      expect(action).toHaveBeenCalledExactlyOnceWith(
        "open",
        "other",
        undefined,
        undefined,
      );
      expect(wrapper.get(".workspace-name").text()).toBe(
        mobile ? "Other notes" : "Current notes",
      );
      expect(!!openMenu(wrapper)).toBe(false);
      expect(
        wrapper.get<HTMLDialogElement>(".navigation-drawer").element.open,
      ).toBe(false);
      expect(wrapper.find(".workspace-entry").exists()).toBe(false);
    },
  );

  it("keeps the current workspace and surfaces a failed switch", async () => {
    vi.mocked(action).mockRejectedValueOnce(
      new Error("Cannot focus this workspace."),
    );
    const wrapper = mount(App, { attachTo: document.body });
    await settleViews();
    await wrapper
      .get('button[aria-label="⟦navigation.openNavigation⟧"]')
      .trigger("click");
    await wrapper.get(".workspace-menu").trigger("click");
    await flushPromises();
    await wrapper.get('[aria-current="true"]').trigger("click");
    await settleViews();
    expect(wrapper.get(".workspace-name").text()).toBe("Garden");
    const dialog = wrapper.get("dialog.error-dialog[open]");
    expect(dialog.text()).toContain("Garden");
    expect(dialog.text()).toContain("⟦localization.unknownError⟧");
    await dialog.trigger("cancel");
    expect(wrapper.find(".workspace-notice").exists()).toBe(false);
    expect(wrapper.find("dialog.error-dialog").exists()).toBe(false);
    expect(action).toHaveBeenCalledExactlyOnceWith(
      "open",
      "garden",
      undefined,
      undefined,
    );
  });
});

describe("file drops", () => {
  it("suppresses file navigation without cancelling pane drags", async () => {
    const wrapper = mount(App);
    await settleViews();
    const dispatch = (type: string, types: string[]) => {
      const event = new Event(type, { cancelable: true });
      Object.defineProperty(event, "dataTransfer", { value: { types } });
      return window.dispatchEvent(event);
    };
    for (const type of ["dragover", "drop"]) {
      expect(dispatch(type, ["Files"])).toBe(false);
      expect(dispatch(type, ["application/x-situate-pane"])).toBe(true);
    }
    wrapper.unmount();
    expect(dispatch("drop", ["Files"])).toBe(true);
  });

  it("routes the native drop only to the uncovered chat at its position", async () => {
    mount(App);
    await settleViews();
    const pane = document.createElement("section");
    pane.className = "chat-pane";
    const content = pane.appendChild(document.createElement("textarea"));
    const dialog = pane.appendChild(document.createElement("dialog"));
    const dropped = vi.fn();
    pane.addEventListener("chat-file-drop", dropped);
    const hitTest = vi
      .fn()
      .mockReturnValueOnce(document.body)
      .mockReturnValueOnce(dialog)
      .mockReturnValueOnce(content);
    const original = Object.getOwnPropertyDescriptor(
      document,
      "elementFromPoint",
    );
    Object.defineProperty(document, "elementFromPoint", {
      configurable: true,
      value: hitTest,
    });
    try {
      const callback = vi
        .mocked(listen)
        .mock.calls.find(([event]) => event === "chat-file-drop")![1];
      for (const id of ["outside", "dialog", "chat"])
        callback({
          event: "chat-file-drop",
          id: 1,
          payload: { id, x: 120, y: 240 },
        });
      expect(hitTest).toHaveBeenCalledWith(120, 240);
      expect(dropped).toHaveBeenCalledExactlyOnceWith(
        expect.objectContaining({ detail: "chat" }),
      );
    } finally {
      if (original)
        Object.defineProperty(document, "elementFromPoint", original);
      else Reflect.deleteProperty(document, "elementFromPoint");
    }
  });
});

describe("visual viewport", () => {
  it("overrides the bottom inset only for an unzoomed occluded viewport", async () => {
    vi.stubGlobal("innerHeight", 800);
    const viewport = Object.assign(new EventTarget(), {
      height: 800,
      offsetTop: 0,
      scale: 1,
    });
    vi.stubGlobal("visualViewport", viewport);
    mount(App, { attachTo: document.body });
    await settleViews();
    const style = document.documentElement.style;
    expect(style.getPropertyValue("--app-safe-area-bottom")).toBe("");
    for (const [height, scale, inset] of [
      [430, 1, "0px"],
      [400, 2, ""],
      [430, 1, "0px"],
      [800, 1, ""],
    ] as const) {
      Object.assign(viewport, { height, scale });
      viewport.dispatchEvent(new Event("resize"));
      expect(style.getPropertyValue("--app-safe-area-bottom")).toBe(inset);
    }
  });
  it("releases viewport styles and listeners on unmount", async () => {
    const viewport = Object.assign(new EventTarget(), {
      height: 400,
      offsetTop: 20,
      scale: 1,
    });
    vi.stubGlobal("visualViewport", viewport);
    const wrapper = mount(App, { attachTo: document.body });
    await settleViews();
    expect(
      document.documentElement.style.getPropertyValue("--app-viewport-height"),
    ).toBe("400px");
    expect(
      document.documentElement.style.getPropertyValue("--app-viewport-top"),
    ).toBe("20px");
    expect(
      document.documentElement.style.getPropertyValue("--app-safe-area-bottom"),
    ).toBe("0px");
    wrapper.unmount();
    viewport.dispatchEvent(new Event("resize"));
    viewport.dispatchEvent(new Event("scroll"));
    window.dispatchEvent(new Event("resize"));
    expect(
      document.documentElement.style.getPropertyValue("--app-viewport-height"),
    ).toBe("");
    expect(
      document.documentElement.style.getPropertyValue("--app-viewport-top"),
    ).toBe("");
    expect(
      document.documentElement.style.getPropertyValue("--app-safe-area-bottom"),
    ).toBe("");
  });
});

it("routes native mouse history signals to the displayed workspace", async () => {
  const wrapper = mount(App, { attachTo: document.body });
  await settleViews();
  await wrapper.get(".open-navigation").trigger("click");
  await wrapper.get(".settings-action").trigger("click");
  await settleViews();
  expect(wrapper.find(".settings-view").exists()).toBe(true);

  const subscription = vi
    .mocked(listen)
    .mock.calls.find(([event]) => event === "mouse-history");
  expect(subscription?.[2]?.target).toBe("workspace-test");
  async function signal(payload: string) {
    subscription![1]({ event: "mouse-history", id: 1, payload });
    await settleViews();
  }

  await signal("unknown");
  expect(wrapper.find(".settings-view").exists()).toBe(true);
  await signal("back");
  expect(wrapper.find(".view-chooser").exists()).toBe(true);
  await signal("forward");
  expect(wrapper.find(".settings-view").exists()).toBe(true);
  expect(action).not.toHaveBeenCalled();
});

describe("Android Back", () => {
  it("dismisses supplementary popovers and ignores their retained closed surfaces", async () => {
    mount(App, { attachTo: document.body });
    await settleViews();
    const popup = mount(SituatePopover, {
      attachTo: document.body,
      props: {
        open: true,
        label: "Supplementary help",
        onClose: () => {
          void popup.setProps({ open: false });
        },
      },
    });
    await flushPromises();
    expect(popup.get("[popover]").element.matches(":popover-open")).toBe(true);
    await pressBack();
    expect(popup.emitted("close")).toHaveLength(1);
    expect(popup.get("[popover]").element.matches(":popover-open")).toBe(false);
    expect(action).not.toHaveBeenCalled();
    await pressBack();
    expect(action).toHaveBeenCalledExactlyOnceWith(
      "background",
      undefined,
      undefined,
      undefined,
    );
  });
  it("leaves creation when Back reaches the app after the IME has closed", async () => {
    const wrapper = mount(App, { attachTo: document.body });
    await settleViews();
    await openEntry(wrapper);
    await wrapper.get(".primary-choice").trigger("click");
    await settleViews();
    await wrapper.get(".skip").trigger("click");
    await settleViews();
    const field = wrapper.get<HTMLInputElement>("#workspace-name");
    field.element.focus();
    await field.setValue("Unsubmitted draft");
    await pressBack();
    expect(wrapper.find(".creation").exists()).toBe(false);
    expect(wrapper.find(".workspace-entry").exists()).toBe(true);
    expect(document.activeElement).toBe(wrapper.get(".primary-choice").element);
    expect(action).not.toHaveBeenCalled();
  });
  it("dismisses the workspace menu before its navigation drawer without closing the workspace", async () => {
    const wrapper = mount(App, { attachTo: document.body });
    await settleViews();
    await wrapper
      .get('button[aria-label="⟦navigation.openNavigation⟧"]')
      .trigger("click");
    await wrapper.get(".workspace-menu").trigger("click");
    await flushPromises();
    const drawer = wrapper.get<HTMLDialogElement>(".navigation-drawer");
    expect(drawer.element.open).toBe(true);
    expect(!!openMenu(wrapper)).toBe(true);

    await pressBack();
    expect(!!openMenu(wrapper)).toBe(false);
    expect(drawer.element.open).toBe(true);
    expect(document.activeElement).toBe(wrapper.get(".workspace-menu").element);

    await pressBack();
    expect(drawer.element.open).toBe(false);
    expect(
      wrapper
        .get('button[aria-label="⟦navigation.openNavigation⟧"]')
        .attributes("aria-expanded"),
    ).toBe("false");
    expect(wrapper.find(".view-chooser").exists()).toBe(true);
    expect(action).not.toHaveBeenCalled();
  });

  it("keeps removal confirmation above a background workspace actions menu", async () => {
    const wrapper = mount(App, { attachTo: document.body });
    await settleViews();
    const confirmation = await openRemovalConfirmation(wrapper);
    await wrapper.get(".row-actions").trigger("click");
    await flushPromises();
    expect(confirmation.element.open).toBe(true);
    expect(
      wrapper.get(".workspace-action-menu").element.matches(":popover-open"),
    ).toBe(true);

    await pressBack();
    expect(confirmation.element.open).toBe(false);
    expect(
      wrapper.get(".workspace-action-menu").element.matches(":popover-open"),
    ).toBe(true);
    expect(wrapper.find(".workspace-entry").exists()).toBe(true);
    expect(action).not.toHaveBeenCalled();
  });

  it("ignores a menu retained inside a closed drawer", async () => {
    const wrapper = mount(App, { attachTo: document.body });
    await settleViews();
    await wrapper
      .get('button[aria-label="⟦navigation.openNavigation⟧"]')
      .trigger("click");
    await wrapper.get(".workspace-menu").trigger("click");
    await flushPromises();
    await wrapper
      .get('button[aria-label="⟦navigation.closeNavigation⟧"]')
      .trigger("click");
    expect(
      wrapper.get<HTMLDialogElement>(".navigation-drawer").element.open,
    ).toBe(false);
    expect(!!openMenu(wrapper)).toBe(true);

    await pressBack();
    expect(action).toHaveBeenCalledExactlyOnceWith(
      "background",
      undefined,
      undefined,
      undefined,
    );
    expect(wrapper.find(".view-chooser").exists()).toBe(true);
  });

  it("cancels removal before leaving the entry, then focuses Open navigation on return", async () => {
    const wrapper = mount(App, { attachTo: document.body });
    await settleViews();
    const confirmation = await openRemovalConfirmation(wrapper);

    await pressBack();
    expect(confirmation.element.open).toBe(false);
    expect(wrapper.find(".workspace-entry").exists()).toBe(true);
    expect(document.activeElement).toBe(wrapper.get(".row-actions").element);

    await pressBack();
    expect(wrapper.find(".view-chooser").exists()).toBe(true);
    expect(document.activeElement).toBe(
      wrapper.get('button[aria-label="⟦navigation.openNavigation⟧"]').element,
    );
    expect(
      wrapper.get<HTMLDialogElement>(".navigation-drawer").element.open,
    ).toBe(false);
    expect(action).not.toHaveBeenCalled();
  });
});
