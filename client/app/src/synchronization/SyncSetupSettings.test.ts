import { invoke } from "@tauri-apps/api/core";
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { afterEach, describe, expect, it, vi } from "vitest";
import { t, type MessageKey } from "@situate/localization";
import {
  dismissIncident,
  recoveryState,
  resetIncidents,
} from "../errors/runtime";
import { incidentDetails, recoveryReportEvidence } from "../errors/report";
import { updates } from "../updates/runtime";
import SyncSetupSettings from "./SyncSetupSettings.vue";
import SyncExchangeSettings from "./SyncExchangeSettings.vue";
import SyncLocalOnly from "./SyncLocalOnly.vue";
import type { ExchangeStatus } from "./exchange-status";
import type { SetupStatus } from "./setup";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async () => ({ kind: "cancelled" })),
}));
const ipc = vi.mocked(invoke);
const scope = "garden";
const email = "owner@example.test";
const saved = { kind: "savedAccounts", emails: [email] };
const previous = { bindingId: "original", reason: "folderChanged" } as const;
const local = { kind: "status", status: "localAfterPrevious" };
const key = {
  kind: "key",
  key: "sample-recovery-key",
  confirmationId: "key-review",
};
const candidate = {
  kind: "prepared",
  folder: "/Projects/Garden",
  copy: "copy",
  confirmationId: "folder-review",
};
const status: ExchangeStatus = {
  bindingId: previous.bindingId,
  phase: "unavailable",
  checkId: null,
  knownPending: false,
  lastIntegratedAt: null,
};

enableAutoUnmount(afterEach);
afterEach(() => {
  ipc.mockReset();
  resetIncidents();
});

function holdReply() {
  let resolve!: (value: unknown) => void;
  ipc.mockReturnValueOnce(
    new Promise((done) => {
      resolve = done;
    }),
  );
  return async (reply: unknown) => {
    resolve(reply);
    await flushPromises();
  };
}

async function click(label: MessageKey) {
  const surface = document.querySelector("dialog[open]") ?? document;
  const button = Array.from(surface.querySelectorAll("button")).find(
    (element) =>
      !element.closest("dialog:not([open])") &&
      element.textContent.trim() === t(label),
  );
  if (!button) throw new Error(`Missing button: ${label}`);
  button.focus();
  button.click();
  await flushPromises();
}

async function chooseAccount(address = email) {
  const button = Array.from(
    document.querySelectorAll<HTMLButtonElement>("dialog[open] .sync-choice"),
  ).find((item) => item.textContent.trim() === address);
  if (!button) throw new Error("Missing saved account");
  button.click();
  await flushPromises();
}

function preparationId() {
  const args = ipc.mock.calls.find(
    ([command]) => command === "workspace_sync_setup",
  )?.[1];
  if (!args || !("request" in args)) throw new Error("Missing setup request");
  return (args.request as { attemptId: string }).attemptId;
}

function setup(status: SetupStatus = "local") {
  return mount(SyncSetupSettings, {
    attachTo: document.body,
    props: {
      scope,
      status,
      transfer: null,
      workspaceDisplay: candidate.folder,
    },
  });
}
function exchange(changes: Partial<ExchangeStatus> = {}) {
  return mount(SyncExchangeSettings, {
    attachTo: document.body,
    props: {
      scope,
      workspaceName: "Garden",
      exchange: { ...status, ...changes },
    },
  });
}

describe("first upload", () => {
  it("requires a saved key for the selected folder and removes it before sending the confirmation", async () => {
    ipc.mockResolvedValueOnce(saved).mockResolvedValueOnce(key);
    const publish = holdReply();
    const view = setup("localAfterPrevious");
    await click("syncConnection.setUpAgain");
    await chooseAccount();
    const attemptId = preparationId();
    expect(ipc).toHaveBeenCalledWith("workspace_sync_setup", {
      scope,
      request: { action: "prepare", email, attemptId: expect.any(String) },
    });
    expect(view.get("dialog[open]").text()).toContain(candidate.folder);
    expect(view.get("code").text()).toBe(key.key);
    expect(
      view.get('button[type="submit"]').attributes("disabled"),
    ).toBeDefined();
    await view.get('input[type="checkbox"]').setValue(true);
    await click("syncSetup.startUpload");
    expect(ipc).toHaveBeenLastCalledWith("workspace_sync_setup", {
      scope,
      request: {
        action: "startUpload",
        email,
        attemptId,
        confirmationId: key.confirmationId,
      },
    });
    expect(view.text()).not.toContain(key.key);
    expect(view.get('[role="status"]').text()).toBe(t("syncSetup.preparing"));
    expect(view.emitted("status")).toEqual([["pending"]]);
    await view.setProps({
      status: "pending",
      transfer: { state: "waitingForReplies" },
    });
    expect(view.get("h3").text()).toBe(t("syncSetup.waitingForReplies"));
    expect(view.get('[role="status"]').text()).toBe(
      t("syncSetup.uploadAfterReplies"),
    );
    expect(view.find("section button").exists()).toBe(false);
    expect(view.find('[role="progressbar"]').exists()).toBe(false);
    await view.setProps({
      transfer: { state: "working", progress: null },
    });
    expect(view.get("h3").text()).toBe(t("syncSetup.uploading"));
    expect(
      view.get('[role="progressbar"]').attributes("aria-valuenow"),
    ).toBeUndefined();
    await publish({ kind: "published" });
    expect(view.emitted("status")).toEqual([["pending"], ["published"]]);
    await view.setProps({ status: "published", transfer: null });
    expect(view.text()).toContain(t("syncSetup.publishedHelp"));
    expect(view.find("section button").exists()).toBe(false);
  });

  it("asks which account to use and requires a fresh key confirmation after switching", async () => {
    ipc
      .mockResolvedValueOnce(saved)
      .mockResolvedValueOnce(key)
      .mockResolvedValueOnce({ kind: "cancelled" });
    const view = setup();
    await click("syncSetup.begin");
    expect(view.get("dialog[open]").text()).toContain(
      t("syncConnection.addAccount"),
    );
    expect(ipc).not.toHaveBeenCalledWith(
      "workspace_sync_setup",
      expect.anything(),
    );
    await chooseAccount();
    await view.setProps({ status: "pending" });
    await view.get("input").setValue(true);
    await click("workspace.close");
    expect(ipc).toHaveBeenLastCalledWith("workspace_sync_setup", {
      scope,
      request: { action: "cancel", attemptId: preparationId() },
    });
    expect(document.activeElement).toBe(view.get("section button").element);
    const other = "second@example.test";
    ipc
      .mockResolvedValueOnce({ ...saved, emails: [email, other] })
      .mockResolvedValueOnce({
        ...key,
        key: "replacement",
        confirmationId: "other-review",
      });
    await click("syncSetup.continueSetup");
    await chooseAccount(other);
    expect(ipc).toHaveBeenLastCalledWith("workspace_sync_setup", {
      scope,
      request: {
        action: "prepare",
        email: other,
        attemptId: expect.not.stringMatching(preparationId()),
      },
    });
    expect(view.get("code").text()).toBe("replacement");
    expect(
      view.get('button[type="submit"]').attributes("disabled"),
    ).toBeDefined();
  });

  it("resumes an interrupted upload without another key and refreshes an uncertain outcome before reporting", async () => {
    ipc
      .mockResolvedValueOnce(saved)
      .mockResolvedValueOnce({ kind: "resume" })
      .mockRejectedValueOnce(new Error())
      .mockResolvedValueOnce({ ...local, previous });
    const view = setup("pending");
    await view.setProps({
      transfer: {
        state: "attention",
        capacity: true,
        progress: { uploaded: 500000, total: 2000000 },
      },
    });
    expect(view.text()).toContain(t("syncClose.capacity"));
    expect(view.get('[role="progressbar"]').attributes("aria-valuenow")).toBe(
      "500000",
    );
    await click("syncSetup.continueSetup");
    expect(view.find("input").exists()).toBe(false);
    await click("syncSetup.resume");
    expect(ipc).toHaveBeenCalledWith("workspace_sync_setup", {
      scope,
      request: { action: "resumeUpload", email, attemptId: preparationId() },
    });
    expect(view.emitted("status")).toEqual([
      ["pending"],
      ["localAfterPrevious", previous],
    ]);
    expect(view.get('[role="alert"]').text()).toBe(
      t("syncSetup.uploadUnconfirmed"),
    );
    await click("errorRecovery.report");
    expect(recoveryState.page).toBe("report");
    expect(recoveryState.active).toMatchObject({
      scope,
      code: "syncSetup.uploadUnconfirmed",
    });
  });

  it("closes setup without a second upload when already published", async () => {
    ipc
      .mockResolvedValueOnce(saved)
      .mockResolvedValueOnce({ kind: "published" });
    const view = setup();
    await click("syncSetup.begin");
    await chooseAccount();
    expect(view.emitted("status")).toEqual([["published"]]);
    expect(ipc).not.toHaveBeenCalledWith(
      "workspace_sync_setup",
      expect.objectContaining({
        request: expect.objectContaining({ action: "startUpload" }),
      }),
    );
    expect(view.find("dialog[open]").exists()).toBe(false);
  });

  it("distinguishes a recoverable preparation failure from an unexpected reply", async () => {
    const view = setup();
    ipc
      .mockResolvedValueOnce(saved)
      .mockRejectedValueOnce("syncSetup.capacity");
    await click("syncSetup.begin");
    await chooseAccount();
    expect(view.get('[role="alert"]').text()).toBe(t("syncSetup.capacity"));
    expect(view.get("dialog[open]").text()).not.toContain(
      t("errorRecovery.report"),
    );
    await click("errorRecovery.dismiss");
    ipc
      .mockResolvedValueOnce(saved)
      .mockResolvedValueOnce({ kind: "cancelled" });
    await click("syncSetup.begin");
    await chooseAccount();
    expect(recoveryState.active).toMatchObject({
      scope,
      code: "syncSetup.prepareFailed",
    });
    expect(view.emitted("status")).toBeUndefined();
  });
});

describe("keeping a local copy", () => {
  it.each([
    "pluginsBlocked",
    "conversationsBlocked",
    "mixedChangesBlocked",
    "mergeBlocked",
    "applyInterrupted",
  ] as const)(
    "offers a confirmed local exit for %s without claiming there is a comparison",
    async (phase) => {
      const view = exchange({ phase, knownPending: true });
      expect(view.text()).toContain(t(`syncExchange.${phase}`));
      expect(view.text()).not.toContain(
        t("syncExchange.reconciliationRequired"),
      );
      expect(view.text().includes(t("syncExchange.checkAgain"))).toBe(
        phase !== "applyInterrupted",
      );
      await click("syncConnection.disconnectFolder");
      expect(view.get("dialog[open]").text()).toContain(
        t("syncConnection.separateCopies", { action: t("syncRestore.bring") }),
      );
      expect(ipc).not.toHaveBeenCalled();
      ipc.mockResolvedValueOnce(local);
      await click("syncConnection.disconnectFolder");
      expect(ipc).toHaveBeenCalledWith("workspace_sync_setup", {
        scope,
        request: {
          action: "useLocal",
          bindingId: status.bindingId,
          reason: "syncBlocked",
        },
      });
      expect(view.emitted("local")).toHaveLength(1);
    },
  );

  it("keeps the reviewed reason and folder check until the local change is confirmed", async () => {
    const view = mount(SyncLocalOnly, {
      attachTo: document.body,
      props: {
        ...previous,
        scope,
        name: "Garden",
        folder: candidate.folder,
        folderCheck: "verified",
      },
    });
    const finish = holdReply();
    await click("syncConnection.keepLocal");
    expect(view.get("dialog[open]").text()).toContain(candidate.folder);
    await click("syncConnection.keepLocal");
    expect(ipc).toHaveBeenCalledWith("workspace_sync_setup", {
      scope,
      request: { action: "useLocal", ...previous, folderCheck: "verified" },
    });
    expect(view.get('[role="status"]').text()).toBe(t("workspace.working"));
    await view.get("dialog[open]").trigger("cancel");
    expect(view.emitted("local")).toBeUndefined();
    await finish(local);
    expect(view.emitted("local")).toEqual([[previous]]);
  });

  it("lets the user retry a busy workspace and rejects a different binding", async () => {
    const view = exchange({ reason: "accountChanged" });
    await click("syncPilot.account");
    expect(view.emitted("account")).toHaveLength(1);
    ipc
      .mockRejectedValueOnce("syncSetup.workspaceBusy")
      .mockResolvedValueOnce({ ...local, previous });
    async function confirm() {
      await click("syncConnection.keepLocal");
      await click("syncConnection.keepLocal");
    }
    await confirm();
    expect(view.get('[role="alert"]').text()).toBe(t("syncManagement.busy"));
    await click("errorRecovery.dismiss");
    expect(document.activeElement).toBe(view.get("section button").element);
    await confirm();
    expect(view.emitted("local")).toEqual([[previous]]);
    ipc.mockResolvedValueOnce({
      ...local,
      previous: { ...previous, bindingId: "other" },
    });
    await view.setProps({
      exchange: { ...status, bindingId: "new", reason: "accountChanged" },
    });
    await confirm();
    expect(view.emitted("local")).toHaveLength(1);
    expect(recoveryState.active).toMatchObject({
      scope,
      code: "syncSetup.useLocalFailed",
    });
  });
});

describe("exchange actions", () => {
  it.each([
    "localStorageFull",
    "serviceStorageFull",
    "snapshotTooLarge",
    "pluginManifestUnreadable",
    "updateRequired",
    "connectionFailed",
    "downloadInvalid",
    "uploadUnconfirmed",
  ] as const)(
    "reports %s only after the check ticket matches an early status",
    async (phase) => {
      const view = exchange();
      const reply = holdReply();
      await click("syncExchange.checkAgain");
      expect(ipc).toHaveBeenCalledWith("workspace_sync_runtime", {
        scope,
        request: { action: "syncNow" },
      });
      await view.setProps({ exchange: { ...status, checkId: 2, phase } });
      expect(view.find('[role="alert"]').exists()).toBe(false);
      await reply({
        scope,
        status: { ...status, checkId: 2, phase: "checking" },
      });
      expect(view.get('[role="alert"]').text()).toBe(
        t(`syncExchange.${phase}`),
      );
      await click("errorRecovery.dismiss");
      expect(view.find("dialog[open]").exists()).toBe(false);
    },
  );

  it.each(["pluginManifestUnreadable", "updateRequired"] as const)(
    "explains %s after a background check without opening a dialog",
    (phase) => {
      const view = exchange({ phase });
      expect(view.get("section").text()).toContain(t(`syncExchange.${phase}`));
      expect(view.text()).toContain(t("syncExchange.checkAgain"));
      expect(view.text()).not.toContain(t("syncExchange.unavailableHelp"));
      expect(view.find("dialog[open]").exists()).toBe(false);
    },
  );

  it("checks for updates only on request and routes to the existing update controls", async () => {
    const view = exchange({ phase: "updateRequired" });
    expect(view.text()).not.toContain(t("updates.check"));
    try {
      updates.supported = true;
      await flushPromises();
      expect(ipc).not.toHaveBeenCalled();
      await click("updates.check");
      expect(ipc).toHaveBeenCalledWith("updates_check", undefined);
      expect(view.emitted("updates")).toHaveLength(1);
      updates.phase = "ready";
      await flushPromises();
      await click("updates.title");
      expect(view.emitted("updates")).toHaveLength(2);
      expect(ipc).toHaveBeenCalledTimes(1);
    } finally {
      updates.supported = false;
      updates.phase = "current";
    }
  });

  it("offers a safe diagnostic snapshot and starts neither reporting nor repair in the background", async () => {
    const problem = {
      id: "c243306c-af11-493c-9671-6135df741db6",
      stage: "sync_session",
      code: "http_status",
      httpStatus: 503,
      failedChecks: 3,
      firstAt: Date.UTC(2026, 8, 1, 8),
      lastAt: Date.UTC(2026, 8, 1, 9),
      version: "2026.12.42",
      platform: "macos",
      message: "private raw failure",
    };
    const writeText = vi
      .fn()
      .mockResolvedValueOnce(undefined)
      .mockRejectedValueOnce(new Error("denied"));
    vi.stubGlobal("navigator", { clipboard: { writeText } });
    try {
      const view = exchange({ phase: "connectionFailed", problem });
      expect(recoveryState.page).toBeNull();
      expect(view.find("dialog[open]").exists()).toBe(false);
      expect(view.get("details").attributes("open")).toBeUndefined();
      await view.get("summary").trigger("click");
      await click("syncProblem.copy");
      const details = writeText.mock.calls[0][0];
      expect(details).toBe(view.get("pre").text());
      for (const token of [
        problem.id,
        "503",
        "sync_session",
        "http_status",
        "2026-09-01T08:00:00",
        "2026-09-01T09:00:00",
        "macos",
        "2026.12.42",
      ])
        expect(details).toContain(token);
      for (const token of [
        scope,
        previous.bindingId,
        "Garden",
        problem.message,
      ])
        expect(details).not.toContain(token);
      expect(view.text()).toContain(t("syncProblem.copied"));
      await click("syncProblem.copy");
      expect(view.get('[role="alert"]').text()).toBe(
        t("syncProblem.copyFailed"),
      );
      await click("errorRecovery.dismiss");
      await click("errorRecovery.report");
      expect(recoveryState.page).toBe("report");
      const incident = recoveryState.active!;
      expect(incident.code).toBe("syncExchange.connectionFailed");
      const report = recoveryReportEvidence(incident, "0.1.0");
      expect(report).toContain("http_status");
      expect(report).not.toContain(problem.id);
      expect(report).not.toContain(problem.message);
      dismissIncident();
      await click("errorRecovery.repair");
      expect(recoveryState.page).toBe("repair");
      expect(recoveryState.active).toBe(incident);
      expect(incidentDetails(incident, "0.1.0")).toContain("sync_session");
      dismissIncident();
      await view.setProps({ exchange: { ...status, phase: "quiet" } });
      expect(view.find("details").exists()).toBe(false);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("keeps unexpected diagnostic values out of the displayed and shared evidence", async () => {
    const privateText = "/private/Notes";
    const view = exchange({
      phase: "unavailable",
      problem: {
        id: privateText,
        stage: "sync_" + privateText,
        code: privateText,
        version: privateText,
        platform: privateText,
        firstAt: -1,
        lastAt: Number.MAX_SAFE_INTEGER,
        failedChecks: -1,
        httpStatus: 900,
      },
    });
    const details = view.get("pre").text();
    expect(details).not.toContain(privateText);
    expect(details).not.toContain("900");
    await click("errorRecovery.report");
    expect(
      recoveryReportEvidence(recoveryState.active!, "0.1.0"),
    ).not.toContain(privateText);
  });

  it("ignores stale checks and distinguishes unknown access from a changed account", async () => {
    const blocked = { ...status, reason: "accessUnknown" } as const;
    const view = exchange(blocked);
    for (const [checkId, reason, message] of [
      [4, "accessUnknown", "syncConnection.accessUnknown"],
      [5, "accountChanged", "syncExchange.actionFailed"],
    ] as const) {
      const checking = { ...status, phase: "checking", checkId } as const;
      ipc.mockResolvedValueOnce({ scope, status: checking });
      await click("syncConnection.checkAccess");
      await view.setProps({ exchange: checking });
      await view.setProps({ exchange: { ...blocked, checkId: checkId - 1 } });
      expect(view.find("dialog[open]").exists()).toBe(false);
      await view.setProps({ exchange: { ...blocked, checkId, reason } });
      expect(view.get('[role="alert"]').text()).toBe(t(message));
      await click("errorRecovery.dismiss");
    }
  });

  it("does not attribute a later storage failure to a superseded request", async () => {
    const view = exchange();
    const reply = holdReply();
    await click("syncExchange.checkAgain");
    await view.setProps({
      exchange: { ...status, phase: "serviceStorageFull", checkId: 7 },
    });
    await reply({
      scope,
      status: { ...status, phase: "checking", checkId: 6 },
    });
    expect(view.find("dialog[open]").exists()).toBe(false);
    const stale = holdReply();
    await click("syncExchange.checkAgain");
    await view.setProps({ exchange: { ...status, bindingId: "replacement" } });
    await stale({ scope, status: null });
    expect(view.find("dialog[open]").exists()).toBe(false);
    expect(
      view.get(".exchange-actions > button").attributes("disabled"),
    ).toBeUndefined();
  });

  it("warns about pending changes and rejects an unconfirmed stop", async () => {
    const view = exchange({ phase: "pending", knownPending: true });
    await click("syncExchange.stop");
    expect(view.get("dialog[open]").text()).toContain(
      t("syncExchange.stopPending"),
    );
    await click("navigation.cancel");
    expect(ipc).not.toHaveBeenCalled();
    await click("syncExchange.stop");
    ipc.mockResolvedValueOnce({ scope, status });
    await click("syncExchange.stopConfirm");
    expect(ipc).toHaveBeenCalledWith("workspace_sync_runtime", {
      scope,
      request: { action: "pause" },
    });
    expect(view.get('[role="alert"]').text()).toBe(
      t("syncExchange.stopFailed"),
    );
  });

  it("resumes with the workspace account and allows another attempt after failure", async () => {
    const view = exchange({ phase: "signInRequired" });
    ipc.mockResolvedValueOnce(saved).mockRejectedValueOnce(new Error());
    await click("syncPilot.signIn");
    expect(ipc).toHaveBeenLastCalledWith("workspace_sync_runtime", {
      scope,
      request: { action: "resume", email },
    });
    expect(view.get('[role="alert"]').text()).toBe(
      t("syncExchange.actionFailed"),
    );
    await click("errorRecovery.dismiss");
    ipc
      .mockResolvedValueOnce(saved)
      .mockResolvedValueOnce({ scope, status: { ...status, phase: "quiet" } });
    await click("syncPilot.signIn");
    expect(view.find("dialog[open]").exists()).toBe(false);
  });
});

describe("reconnecting a paused copy", () => {
  it("shows the iOS Documents label when confirming a folder", async () => {
    const view = exchange({ phase: "paused" });
    const path = "Notes/Garden";
    const folder = JSON.stringify({
      key: "native.provider.documents.path",
      params: { path },
    });
    ipc
      .mockResolvedValueOnce(saved)
      .mockResolvedValueOnce({ ...candidate, folder });
    await click("syncReconnect.action");
    expect(view.get("dialog[open] dd").text()).toBe(
      t("native.provider.documents.path", { path }),
    );
  });

  it("requires review of the prepared folder and prevents cancellation during confirmation", async () => {
    const view = exchange({ phase: "paused" });
    ipc.mockResolvedValueOnce(saved).mockResolvedValueOnce(candidate);
    const finish = holdReply();
    await click("syncReconnect.action");
    expect(ipc).toHaveBeenLastCalledWith("workspace_sync_reconnect", {
      scope,
      request: { action: "prepare", email },
    });
    expect(view.get("dialog[open] dd").text()).toBe(candidate.folder);
    await click("syncExchange.resume");
    await view.get("dialog[open]").trigger("cancel");
    expect(ipc).toHaveBeenLastCalledWith("workspace_sync_reconnect", {
      scope,
      request: { action: "confirm", confirmationId: candidate.confirmationId },
    });
    expect(view.findAll("dialog[open] button:enabled")).toHaveLength(0);
    await finish({ kind: "resumed" });
    expect(view.find("dialog[open]").exists()).toBe(false);
  });

  it("cancels the reviewed candidate and releases a late candidate after leaving settings", async () => {
    const view = exchange({ phase: "paused" });
    ipc
      .mockResolvedValueOnce(saved)
      .mockResolvedValueOnce(candidate)
      .mockResolvedValueOnce({ kind: "cancelled" });
    await click("syncReconnect.action");
    await click("navigation.cancel");
    expect(ipc).toHaveBeenLastCalledWith("workspace_sync_reconnect", {
      scope,
      request: { action: "cancel", confirmationId: candidate.confirmationId },
    });
    expect(document.activeElement?.textContent).toBe(t("syncReconnect.action"));
    ipc.mockResolvedValueOnce(saved);
    const finish = holdReply();
    await click("syncReconnect.action");
    await view.setProps({ exchange: status });
    await finish({ ...candidate, confirmationId: "late" });
    expect(ipc).toHaveBeenLastCalledWith("workspace_sync_reconnect", {
      scope,
      request: { action: "cancel", confirmationId: "late" },
    });
  });

  it("offers download guidance for an unverified copy and clears a failed confirmation", async () => {
    const view = exchange({ phase: "paused" });
    ipc
      .mockResolvedValueOnce(saved)
      .mockRejectedValueOnce("syncReconnect.unverified");
    await click("syncReconnect.action");
    expect(view.get('[role="alert"]').text()).toBe(
      t("syncReconnect.unverified", { download: t("syncRestore.bring") }),
    );
    await click("errorRecovery.dismiss");
    ipc
      .mockResolvedValueOnce(saved)
      .mockResolvedValueOnce(candidate)
      .mockResolvedValueOnce({ kind: "cancelled" });
    await click("syncReconnect.action");
    await click("syncExchange.resume");
    expect(view.get('[role="alert"]').text()).toBe(
      t("syncExchange.actionFailed"),
    );
    expect(view.find("dd").exists()).toBe(false);
  });
});
