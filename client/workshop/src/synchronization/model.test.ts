import { describe, expect, it } from "vitest";
import {
  applySyncAction,
  canSimulateManagementOutcome,
  createSyncStore,
  emailCode,
  linkedRemote,
  matchesLocalCopy,
  needsSyncReconciliation,
  openSyncPage,
  personalAccount,
  recoveryKey,
  syncedWorkspaces,
  workAccount,
  type SyncAction,
  type SyncMode,
  type SyncPage,
} from "./model";

const completedAt = Date.UTC(2026, 9, 14, 9, 35);

const fieldNotes = {
  id: "sample-1",
  name: "Field notes",
  display: "/Example/Workspaces/Field notes",
};

function example(scenario: string, mode: SyncMode = "settings") {
  const store = createSyncStore(scenario);
  const page = openSyncPage(
    mode,
    mode === "settings" ? fieldNotes.id : null,
    store.accounts,
  );
  return {
    store,
    page,
    send: (action: SyncAction) =>
      applySyncAction(page, store, action, [fieldNotes]),
  };
}

function copyDeletionCode(page: SyncPage) {
  const confirmation = page.confirmation;
  const verification =
    confirmation?.kind === "delete-copy" ? confirmation.verification : null;
  if (!verification || verification === "verified")
    throw new Error("Expected a pending synced copy deletion code");
  return verification.code;
}

describe("unavailable previous connection", () => {
  it("keeps the previous copy evidence and starts a distinct copy only after explicit setup", () => {
    const { page, store, send } = example("sync-settings-account-changed");
    const previous = structuredClone(store.unavailableBindings[fieldNotes.id]);
    send({ type: "setup" });
    expect(page.step).toBe("overview");
    send({ type: "confirm", confirmation: { kind: "use-local" } });
    send({ type: "dismiss-confirm" });
    expect(store.unavailableBindings[fieldNotes.id]).toEqual(previous);
    expect(linkedRemote(store, fieldNotes.id)).toBeUndefined();

    send({ type: "confirm", confirmation: { kind: "use-local" } });
    send({ type: "accept-confirm" });
    expect(linkedRemote(store, fieldNotes.id)).toBeUndefined();
    send({ type: "setup" });
    send({ type: "continue" });
    send({ type: "cancel-setup" });
    expect(linkedRemote(store, fieldNotes.id)).toBeUndefined();
    send({ type: "setup" });
    send({ type: "continue" });
    send({ type: "key-saved" });
    const copy = linkedRemote(store, fieldNotes.id);
    expect(copy).toMatchObject({ account: personalAccount, ready: false });
    expect(copy?.id).not.toBe(previous?.previous.id);
    expect(copy?.key).not.toBe(previous?.previous.key);
    expect(store.unavailableBindings[fieldNotes.id]).toEqual({
      ...previous,
      localOnly: true,
    });
  });

  it("archives only the confirmed deleted account's links", () => {
    const { page, store, send } = example("sync-settings-two-accounts");
    const previous = structuredClone(linkedRemote(store, fieldNotes.id));
    page.intent = "account";
    page.step = "account-settings";
    page.account = personalAccount;
    send({
      type: "account-action",
      email: personalAccount,
      operation: "delete-account",
    });
    send({ type: "accept-confirm" });
    send({ type: "verify-code", code: emailCode });
    expect(linkedRemote(store, fieldNotes.id)).toEqual(previous);
    send({ type: "accept-confirm" });
    expect(page.deletedAccount).toBe(personalAccount);
    expect(store.accounts).toEqual([workAccount]);
    expect(linkedRemote(store, fieldNotes.id)).toBeUndefined();
    expect(store.unavailableBindings[fieldNotes.id]).toMatchObject({
      cause: "account-deleted",
      previous,
      localOnly: false,
    });
    expect(linkedRemote(store, "sample-2")?.account).toBe(workAccount);
  });
});

describe("conflict review", () => {
  it("keeps sync paused until every current conflict has an applied choice", () => {
    const { store, page, send } = example("sync-working-conflict");
    const id = fieldNotes.id;
    page.step = "conflicts";
    const note = {
      type: "resolve-conflict",
      id: "weekend-plan",
      revision: 1,
      choice: "remote",
    } as const;
    send({ ...note, revision: 0 });
    send({ ...note, choice: "both" });
    send({ ...note, fail: true });
    expect(page.problem).toBe("conflict-apply");
    expect(store.conflicts[id]).toHaveLength(3);
    expect(store.resolutions[id]).toBeUndefined();
    send({ type: "dismiss-problem" });
    send(note);
    send({
      type: "resolve-conflict",
      id: "field-photos",
      revision: 1,
      choice: "both",
    });
    expect(store.statuses[id]).toBe("conflict");
    expect(store.conflicts[id]).toHaveLength(1);
    send({
      type: "resolve-conflict",
      id: "reading-list",
      revision: 1,
      choice: "local",
    });
    expect(store.conflicts[id]).toEqual([]);
    expect(store.statuses[id]).toBe("sending");
    expect(store.resolutions[id]?.map(({ choice }) => choice)).toEqual([
      "remote",
      "both",
      "local",
    ]);
    expect(store.resolutions[id]?.at(-1)?.conflict.versions.remote).toEqual([
      "Sort saved articles by the author's name.",
    ]);
    expect(page.step).toBe("conflicts");
  });
});

describe("synchronization account context", () => {
  it("waits for verification, account creation and a saved key before linking", () => {
    const { store, page, send } = example("sync-settings-signed-out");
    send({ type: "setup" });
    send({ type: "request-code", email: "new@example.com" });
    send({ type: "verify-code", code: "000000" });
    expect(store.accounts).toEqual([]);
    send({ type: "verify-code", code: emailCode });
    expect(page.step).toBe("create-account");
    expect(store.accounts).toEqual([]);
    send({ type: "create-account" });
    expect(store.accounts).toEqual(["new@example.com"]);
    send({ type: "continue" });
    expect(linkedRemote(store, fieldNotes.id)).toBeUndefined();
    send({ type: "cancel-setup" });
    expect(store.accounts).toEqual(["new@example.com"]);
    send({ type: "setup" });
    send({ type: "continue" });
    send({ type: "key-saved" });
    expect(linkedRemote(store, fieldNotes.id)).toMatchObject({
      name: "Field notes",
      account: "new@example.com",
      ready: false,
    });
    expect(syncedWorkspaces(store, "new@example.com")).toEqual([]);
  });

  it("preserves multiple accounts and does not select a workspace from the other account", () => {
    const { store, page, send } = example(
      "sync-no-open-workspace-two-accounts",
      "bring",
    );
    send({ type: "choose-account", email: workAccount });
    expect(
      syncedWorkspaces(store, page.account).map(({ name }) => name),
    ).toEqual(["Reading room"]);
    send({ type: "choose-workspace", id: "sample-1" });
    expect(page).toMatchObject({ remoteId: null, step: "overview" });
    expect(store.accounts).toEqual([personalAccount, workAccount]);
  });

  it("requires the selected workspace’s key and reconnects without changing its folder", () => {
    const { store, page, send } = example(
      "sync-no-open-workspace-two-accounts",
      "bring",
    );
    send({ type: "choose-account", email: personalAccount });
    send({ type: "choose-workspace", id: "sample-1" });
    send({ type: "use-key" });
    send({ type: "verify-key", key: recoveryKey(3) });
    expect(page.step).toBe("use-key");
    send({ type: "verify-key", key: recoveryKey(1) });
    expect(page.step).toBe("reconnect-copy");
    expect(send({ type: "open-local-copy" })).toEqual(fieldNotes);
    expect(linkedRemote(store, fieldNotes.id)?.devices).toContain(
      "This device",
    );
  });

  it("downloads a separate copy after approval without changing the existing copy", () => {
    const { store, page, send } = example(
      "sync-no-open-workspace-two-accounts",
      "bring",
    );
    send({ type: "choose-account", email: personalAccount });
    send({ type: "choose-workspace", id: fieldNotes.id });
    send({ type: "download-separate-copy" });
    expect(page.step).toBe("next");
    send({ type: "pair" });
    send({ type: "pair-side" });
    const requestId = page.pairing!.id;
    send({ type: "approve", requestId });
    send({ type: "approve", requestId });
    expect(page.step).toBe("pair");
    send({ type: "pair-side" });
    send({ type: "confirm-match", requestId });
    expect(page.step).toBe("reconnect-copy");
    send({ type: "download-separate-copy" });
    send({ type: "download", folder: "/Example/Workspaces" });
    expect(page).toMatchObject({ step: "location", problem: "folder-exists" });
    send({ type: "dismiss-problem" });
    send({ type: "back" });
    expect(page.step).toBe("reconnect-copy");
    send({ type: "download-separate-copy" });
    send({ type: "download", folder: "/Example/Another folder" });
    const newCopy = send({ type: "finish-download", completedAt })!;
    expect(store.lastSyncedAt).toEqual({ [newCopy.id]: completedAt });
    expect(newCopy.display).toBe("/Example/Another folder/Field notes");
    expect(newCopy.id).not.toBe(fieldNotes.id);
    expect(linkedRemote(store, fieldNotes.id)).toBeUndefined();
    const remote = linkedRemote(store, newCopy.id)!;
    expect(remote.id).toBe(fieldNotes.id);
    expect(matchesLocalCopy(remote, newCopy.id)).toBe(true);
    const reopened = openSyncPage("bring", null, store.accounts);
    reopened.account = personalAccount;
    applySyncAction(
      reopened,
      store,
      { type: "choose-workspace", id: remote.id },
      [fieldNotes, newCopy],
    );
    expect(reopened.workspaceId).toBe(newCopy.id);
  });

  it("requires approval for the current request and allows recovery without a pending request", () => {
    const { store, page, send } = example(
      "sync-no-open-workspace-two-accounts",
      "bring",
    );
    send({ type: "choose-account", email: personalAccount });
    send({ type: "choose-workspace", id: "garden-journal" });
    send({ type: "pair" });
    const old = page.pairing!;
    send({ type: "expire-pair", requestId: old.id });
    expect(page).toMatchObject({ problem: "approval-expired", step: "next" });
    send({ type: "dismiss-problem" });
    send({ type: "pair" });
    expect(page.pairing?.code).not.toBe(old.code);
    send({ type: "pair-side" });
    send({ type: "approve", requestId: old.id });
    expect(page.step).toBe("pair");
    send({ type: "pair-side" });
    send({ type: "use-key" });
    expect(page.pairing?.status).toBe("cancelled");
    send({ type: "verify-key", key: recoveryKey(3) });
    expect(page.step).toBe("location");
    expect(store.links).toEqual({});
  });

  it("rejects an occupied download folder and retains the new path across interruption", () => {
    const store = createSyncStore("sync-no-open-workspace-two-accounts");
    const page = openSyncPage("bring", null, store.accounts);
    const send = (action: SyncAction) =>
      applySyncAction(page, store, action, [
        {
          id: "unrelated-copy",
          name: "Garden journal",
          display: "/Example/Workspaces/Garden journal",
        },
      ]);
    send({ type: "choose-account", email: personalAccount });
    send({ type: "choose-workspace", id: "garden-journal" });
    send({ type: "use-key" });
    send({ type: "verify-key", key: recoveryKey(3) });
    send({ type: "download", folder: "/Example/Workspaces" });
    expect(page).toMatchObject({
      step: "location",
      problem: "folder-exists",
      location: null,
    });
    send({ type: "dismiss-problem" });
    send({ type: "download", folder: "/Example/Another folder" });
    send({ type: "interrupt-download" });
    expect(send({ type: "finish-download", completedAt })).toBeUndefined();
    expect(store.links).toEqual({});
    expect(store.lastSyncedAt).toEqual({});
    send({ type: "dismiss-problem" });
    send({ type: "resume-download" });
    expect(send({ type: "finish-download", completedAt })).toMatchObject({
      id: "garden-journal",
      display: "/Example/Another folder/Garden journal",
    });
  });

  it("keeps the previous key after cancellation or failure and tracks an unconfirmed replacement", () => {
    const { store, page, send } = example("sync-settings-two-accounts");
    const remote = linkedRemote(store, fieldNotes.id)!;
    const unrelated = linkedRemote(store, "sample-2")!;
    const original = remote.key;
    send({ type: "replace" });
    send({ type: "cancel-setup" });
    expect(remote.key).toBe(original);
    expect(remote.pendingKey).toBeUndefined();

    send({ type: "replace" });
    send({ type: "key-saved", outcome: "failed" });
    expect(page.problem).toBe("key-replacement-failed");
    expect(remote.key).toBe(original);
    send({ type: "dismiss-problem" });

    const newKey = store.nextKey;
    send({ type: "replace" });
    send({ type: "key-saved", outcome: "unconfirmed" });
    expect(page).toMatchObject({
      step: "overview",
      problem: "key-replacement-unconfirmed",
    });
    expect(remote.key).toBe(original);
    expect(remote.pendingKey).toBe(newKey);
    send({ type: "dismiss-problem" });
    send({ type: "replace" });
    expect(page.step).toBe("overview");
    send({ type: "check-recovery-key", outcome: "unconfirmed" });
    expect(remote.pendingKey).toBe(newKey);
    send({ type: "dismiss-problem" });
    send({ type: "check-recovery-key" });
    expect(page.recoveryKeyReplaced).toBe(true);
    expect(remote.pendingKey).toBeUndefined();
    expect(remote.key).toBe(newKey);
    expect(unrelated.key).toBe(2);

    const otherDevice = openSyncPage("bring", null, store.accounts);
    otherDevice.account = personalAccount;
    const bring = (action: SyncAction) =>
      applySyncAction(otherDevice, store, action, []);
    bring({ type: "choose-workspace", id: remote.id });
    bring({ type: "use-key" });
    bring({ type: "verify-key", key: recoveryKey(original) });
    expect(otherDevice.step).toBe("use-key");
    bring({ type: "verify-key", key: recoveryKey(newKey) });
    expect(otherDevice.step).toBe("location");
  });

  it("requires a workspace grant to replace its recovery key", () => {
    const { store, page, send } = example(
      "sync-no-open-workspace-two-accounts",
      "manage",
    );
    send({ type: "choose-account", email: personalAccount });
    send({ type: "choose-workspace", id: fieldNotes.id });
    send({ type: "replace" });
    expect(page.intent).not.toBe("replace");
    expect(store.remotes.find(({ id }) => id === fieldNotes.id)?.key).toBe(1);
  });

  it("does not restart from the download flow even when it knows a matching local folder", () => {
    const { store, page, send } = example(
      "sync-no-open-workspace-two-accounts",
      "bring",
    );
    send({ type: "choose-account", email: personalAccount });
    send({ type: "choose-workspace", id: fieldNotes.id });
    expect(page.workspaceId).toBe(fieldNotes.id);
    send({ type: "recovery-options" });
    send({ type: "restart" });
    expect(page.step).toBe("recovery-options");
    expect(store.links).toEqual({});
  });

  function startRestart(send: (action: SyncAction) => unknown) {
    send({ type: "reconnect" });
    send({ type: "continue" });
    send({ type: "choose-workspace", id: fieldNotes.id });
    send({ type: "recovery-options" });
    send({ type: "restart" });
    send({ type: "restart" });
  }

  function uploadRestart(send: (action: SyncAction) => unknown, key: number) {
    send({ type: "start-restart-upload", key });
    for (let unit = 0; unit < 8; unit++)
      send({ type: "restart-upload-step", key, now: 20 });
  }

  it("replaces the selected server copy only after upload, fresh verification and confirmation", () => {
    const { store, page, send } = example("sync-settings-disconnected-copy");
    const remote = store.remotes.find(({ id }) => id === fieldNotes.id)!;
    send({ type: "reconnect" });
    send({ type: "continue" });
    send({ type: "choose-workspace", id: "garden-journal" });
    expect(page.step).toBe("match-copy");
    send({ type: "choose-workspace", id: remote.id });
    send({ type: "recovery-options" });
    send({ type: "restart" });
    send({ type: "key-saved" });
    expect(remote.key).toBe(1);
    expect(store.links).toEqual({});
    send({ type: "restart" });
    expect(page.step).toBe("restart-key");
    send({ type: "back" });
    expect(remote.devices).toEqual(["Home Mac"]);
    expect(remote.ready).toBe(true);

    const other = {
      ...fieldNotes,
      id: "another-copy",
      display: "/Other/Field notes",
    };
    store.links[other.id] = remote.id;
    store.statuses[other.id] = "conflict";
    store.lastSyncedAt[other.id] = 5;
    store.conflicts[other.id] = createSyncStore(
      "sync-working-conflict",
    ).conflicts[fieldNotes.id]!;
    const retainedConflicts = structuredClone(store.conflicts[other.id]);
    send({ type: "restart" });
    const key = page.restart!.key;
    send({ type: "start-restart-upload", key: key - 1 });
    expect(page.step).toBe("restart-key");
    send({ type: "start-restart-upload", key });
    expect(page.step).toBe("restart-upload");
    expect(remote).toMatchObject({
      ready: true,
      key: 1,
      devices: ["Home Mac"],
    });
    expect(store.links).toEqual({ "another-copy": remote.id });
    send({ type: "publish-restart", key, now: 12 });
    expect(store.links).toEqual({ "another-copy": remote.id });

    send({ type: "restart-upload-step", key: key - 1, now: 20 });
    expect(page.restart?.upload.uploadedMegabytes).toBe(0);
    uploadRestart(send, key);
    expect(page.step).toBe("restart-code");
    send({ type: "verify-restart-code", key, code: emailCode, now: 20 });
    expect(page.step).toBe("restart-code");
    expect(store.lastSyncedAt[fieldNotes.id]).toBeUndefined();
    send({ type: "verify-restart-code", key, code: "710001", now: 21 });
    expect(page.step).toBe("restart-replace");
    expect(store.remotes).toContain(remote);
    expect(needsSyncReconciliation(store, other.id)).toBe(false);

    send({ type: "publish-restart", key, now: 600_019 });
    expect(page.step).toBe("overview");
    const successor = linkedRemote(store, fieldNotes.id);
    expect(successor?.id).not.toBe(remote.id);
    expect(successor).toMatchObject({
      ready: true,
      devices: ["This device"],
      key: 11,
    });
    expect(store.remotes).not.toContain(remote);
    expect(store.links["another-copy"]).toBe(remote.id);
    expect(store.statuses[other.id]).toBe("conflict");
    expect(store.lastSyncedAt[fieldNotes.id]).toBe(600_019);
    expect(store.lastSyncedAt[other.id]).toBe(5);
    expect(needsSyncReconciliation(store, other.id)).toBe(true);
    expect(needsSyncReconciliation(store, fieldNotes.id)).toBe(false);
    expect(
      store.remotes.find(({ id }) => id === "garden-journal"),
    ).toMatchObject({ ready: true, key: 3 });

    for (const mode of ["settings", "bring"] as const) {
      const reconnect = openSyncPage(
        mode,
        mode === "settings" ? other.id : null,
        store.accounts,
      );
      const act = (action: SyncAction) =>
        applySyncAction(reconnect, store, action, [other]);
      if (mode === "settings") {
        act({ type: "reconnect" });
        act({ type: "continue" });
      }
      act({ type: "choose-workspace", id: successor!.id });
      if (mode === "settings") {
        act({ type: "use-key" });
        act({ type: "verify-key", key: "SITUATE-DEMO-0011" });
      } else {
        act({ type: "pair" });
        const requestId = reconnect.pairing!.id;
        act({ type: "pair-side" });
        act({ type: "pair-side" });
        act({ type: "confirm-match", requestId });
        expect(reconnect.step).toBe("pair");
        act({ type: "pair-side" });
        act({ type: "approve", requestId });
      }
      expect(reconnect.problem).toBe("copy-needs-reconciliation");
      expect(reconnect.step).toBe("next");
      expect(act({ type: "open-local-copy" })).toBeUndefined();
      expect(store.links[other.id]).toBe(remote.id);
      expect(store.statuses[other.id]).toBe("conflict");
      expect(store.lastSyncedAt[other.id]).toBe(5);
      expect(store.conflicts[other.id]).toEqual(retainedConflicts);
    }
  });

  it("leaves the old copy unchanged on cancel and rejects a prior restart's code and publication", () => {
    const { store, page, send } = example("sync-settings-disconnected-copy");
    const before = structuredClone(store.remotes);
    startRestart(send);
    const oldKey = page.restart!.key;
    uploadRestart(send, oldKey);
    send({ type: "verify-restart-code", key: oldKey, code: "710001", now: 21 });
    expect(page.step).toBe("restart-replace");
    send({ type: "cancel-setup" });
    send({ type: "publish-restart", key: oldKey, now: 22 });
    startRestart(send);
    const key = page.restart!.key;
    uploadRestart(send, key);
    send({ type: "verify-restart-code", key: oldKey, code: "710002", now: 21 });
    send({ type: "verify-restart-code", key, code: "710001", now: 21 });
    expect(page.step).toBe("restart-code");
    send({ type: "verify-restart-code", key, code: "710002", now: 21 });
    expect(page.step).toBe("restart-replace");
    send({ type: "publish-restart", key: oldKey, now: 22 });
    expect(page.step).toBe("restart-replace");
    expect(store.remotes).toEqual(before);
    expect(store.links).toEqual({});
  });

  it.each(["verify", "publish"])(
    "keeps the previous copy when verification expires at %s",
    (stage) => {
      const { store, page, send } = example("sync-settings-disconnected-copy");
      const before = structuredClone(store.remotes);
      startRestart(send);
      const key = page.restart!.key;
      uploadRestart(send, key);
      if (stage === "verify") {
        send({
          type: "verify-restart-code",
          key,
          code: "710001",
          now: 600_020,
        });
      } else {
        send({
          type: "verify-restart-code",
          key,
          code: "710001",
          now: 600_019,
        });
        expect(page.step).toBe("restart-replace");
        send({ type: "publish-restart", key, now: 600_020 });
      }
      expect(page.problem).toBe("restart-verification-expired");
      expect(page.step).toBe("overview");
      expect(page.restart).toBeUndefined();
      expect(store.remotes).toEqual(before);
      expect(store.links).toEqual({});
    },
  );

  it("revokes only a confirmed device grant in the selected workspace without linking it", () => {
    const { store, page, send } = example(
      "sync-no-open-workspace-two-accounts",
      "manage",
    );
    const garden = store.remotes.find(({ id }) => id === "garden-journal")!;
    const field = store.remotes.find(({ id }) => id === "sample-1")!;
    send({ type: "choose-account", email: personalAccount });
    send({ type: "choose-workspace", id: garden.id });
    const revoke = {
      type: "confirm",
      confirmation: {
        kind: "revoke",
        device: "Travel Mac",
        remoteId: garden.id,
      },
    } as const;
    send({
      ...revoke,
      confirmation: { ...revoke.confirmation, remoteId: field.id },
    });
    send({ type: "accept-confirm" });
    send(revoke);
    send({ type: "dismiss-confirm" });
    send({ type: "accept-confirm" });
    expect(garden.devices).toContain("Travel Mac");
    send(revoke);
    send({ type: "accept-confirm", unconfirmed: true });
    expect(page.problem).toBe("revoke-unconfirmed");
    expect(garden.devices).toContain("Travel Mac");
    send({ type: "dismiss-confirm" });

    send(revoke);
    send({ type: "accept-confirm" });
    expect(garden.devices).toEqual(["Home Mac"]);
    expect(field.devices).toContain("Travel Mac");
    expect(store.links).toEqual({});
    expect(store.accounts).toEqual([personalAccount, workAccount]);
  });

  it("signs out locally without removing the account or its workspace access", () => {
    const { store, page, send } = example("sync-settings-two-accounts");
    const linked = linkedRemote(store, fieldNotes.id)!;
    send({ type: "account-settings" });
    send({
      type: "account-action",
      email: personalAccount,
      operation: "sign-out-here",
    });
    expect(page.confirmation).toBeNull();
    expect(store.accounts).toEqual([workAccount]);
    expect(store.registered).toContain(personalAccount);
    expect(linkedRemote(store, fieldNotes.id)).toBe(linked);
    expect(linked.devices).toContain("This device");
  });

  it("only requests a new code for the selected sign-in and keeps the link on sign-out", () => {
    const { store, page, send } = example("sync-settings-two-accounts");
    const linked = linkedRemote(store, fieldNotes.id)!;
    send({ type: "account-settings" });
    send({ type: "account-action", email: workAccount, operation: "sign-out" });
    expect(page.confirmation).toBeNull();
    send({
      type: "account-action",
      email: personalAccount,
      operation: "reauthenticate",
    });
    send({ type: "request-code", email: workAccount });
    send({ type: "verify-code", code: emailCode });
    expect(page.email).toBeNull();
    expect(page.step).toBe("reauthenticate");
    send({ type: "request-code", email: personalAccount });
    send({ type: "verify-code", code: "000000" });
    expect(page.step).toBe("reauthenticate");
    send({ type: "verify-code", code: emailCode });
    expect(page.step).toBe("account-settings");
    expect(page.email).toBeNull();
    expect(store.accounts).toEqual([personalAccount, workAccount]);

    const signOut = {
      type: "account-action",
      operation: "sign-out",
      email: personalAccount,
    } as const;
    send(signOut);
    send({ type: "accept-confirm", unconfirmed: true });
    expect(page.problem).toBe("sign-out-unconfirmed");
    expect(store.accounts).toEqual([personalAccount, workAccount]);
    send({ type: "dismiss-confirm" });
    send(signOut);
    send({ type: "accept-confirm" });
    expect(store.accounts).toEqual([workAccount]);
    expect(linkedRemote(store, fieldNotes.id)).toBe(linked);
    expect(linked.devices).toContain("This device");
  });

  it("offers download first and keeps the selected copy until deletion is confirmed", () => {
    const { store, page, send } = example(
      "sync-no-open-workspace-two-accounts",
      "manage",
    );
    send({ type: "choose-account", email: personalAccount });
    send({ type: "choose-workspace", id: "garden-journal" });
    const confirmation = {
      type: "confirm",
      confirmation: { kind: "delete-copy" },
    } as const;
    send(confirmation);
    send({ type: "download-first" });
    expect(page).toMatchObject({
      mode: "bring",
      remoteId: "garden-journal",
      confirmation: null,
    });
    send({ type: "back" });
    expect(page).toMatchObject({ mode: "manage", remoteId: "garden-journal" });

    send(confirmation);
    expect(canSimulateManagementOutcome(page)).toBe(false);
    send({ type: "accept-confirm", unconfirmed: true });
    send({ type: "verify-code", code: emailCode });
    send({ type: "accept-confirm" });
    expect(canSimulateManagementOutcome(page)).toBe(false);
    expect(page.problem).toBeNull();
    expect(page.workspaceId).toBeNull();
    const firstCode = copyDeletionCode(page);
    send({ type: "verify-code", code: firstCode });
    expect(canSimulateManagementOutcome(page)).toBe(true);
    expect(store.remotes.map(({ id }) => id)).toContain("garden-journal");
    send({ type: "accept-confirm", unconfirmed: true });
    expect(page.problem).toBe("deletion-unconfirmed");
    send({ type: "accept-confirm" });
    expect(store.remotes.map(({ id }) => id)).toContain("garden-journal");
    send({ type: "dismiss-confirm" });
    send(confirmation);
    send({ type: "accept-confirm" });
    send({ type: "verify-code", code: firstCode });
    expect(canSimulateManagementOutcome(page)).toBe(false);
    send({ type: "verify-code", code: copyDeletionCode(page) });
    send({ type: "accept-confirm" });
    expect(store.remotes.map(({ id }) => id)).toEqual(["sample-1", "sample-2"]);
    expect(store.accounts).toEqual([personalAccount, workAccount]);
  });

  it("does not carry deletion verification to another copy or to account deletion", () => {
    const { store, page, send } = example(
      "sync-no-open-workspace-two-accounts",
      "manage",
    );
    send({ type: "choose-account", email: personalAccount });
    const startDeletion = (id: string) => {
      send({ type: "choose-workspace", id });
      send({ type: "confirm", confirmation: { kind: "delete-copy" } });
      send({ type: "accept-confirm" });
      return copyDeletionCode(page);
    };
    const gardenCode = startDeletion("garden-journal");
    send({ type: "verify-code", code: gardenCode });
    send({ type: "choose-workspace", id: "sample-1" });
    send({ type: "accept-confirm" });
    const fieldNotesCode = startDeletion("sample-1");
    send({ type: "verify-code", code: gardenCode });
    expect(canSimulateManagementOutcome(page)).toBe(false);
    send({ type: "dismiss-confirm" });
    send({ type: "account-settings" });
    send({
      type: "account-action",
      email: personalAccount,
      operation: "delete-account",
    });
    send({ type: "accept-confirm" });
    send({ type: "verify-code", code: fieldNotesCode });
    expect(page.step).toBe("delete-account-code");
    expect(canSimulateManagementOutcome(page)).toBe(false);
    expect(store.remotes.map(({ id }) => id).sort()).toEqual([
      "garden-journal",
      "sample-1",
      "sample-2",
    ]);
    expect(store.accounts).toEqual([personalAccount, workAccount]);
  });

  it("keeps the server copy when stopping locally, and scopes account deletion", () => {
    const { store, page, send } = example("sync-settings-two-accounts");
    send({ type: "confirm", confirmation: { kind: "stop" } });
    send({ type: "accept-confirm" });
    expect(linkedRemote(store, fieldNotes.id)).toBeUndefined();
    expect(
      syncedWorkspaces(store, personalAccount).map(({ name }) => name),
    ).toContain(fieldNotes.name);
    const account = openSyncPage("manage", null, store.accounts);
    const manage = (action: SyncAction) =>
      applySyncAction(account, store, action, [fieldNotes]);
    manage({ type: "choose-account", email: personalAccount });
    manage({ type: "account-settings" });
    manage({
      type: "account-action",
      email: personalAccount,
      operation: "delete-account",
    });
    expect(canSimulateManagementOutcome(account)).toBe(false);
    manage({ type: "accept-confirm" });
    expect(page.workspaceId).toBe(fieldNotes.id);
    expect(account.step).toBe("delete-account-code");
    expect(store.accounts).toEqual([personalAccount, workAccount]);
    manage({ type: "verify-code", code: emailCode });
    expect(canSimulateManagementOutcome(account)).toBe(true);
    manage({ type: "accept-confirm", unconfirmed: true });
    expect(account.problem).toBe("deletion-unconfirmed");
    expect(store.accounts).toEqual([personalAccount, workAccount]);
    expect(store.remotes).toHaveLength(3);
    manage({ type: "dismiss-confirm" });
    manage({
      type: "account-action",
      email: personalAccount,
      operation: "delete-account",
    });
    manage({ type: "accept-confirm" });
    expect(account.step).toBe("delete-account-code");
    manage({ type: "verify-code", code: emailCode });
    manage({ type: "accept-confirm" });
    expect(store.accounts).toEqual([workAccount]);
    expect(store.remotes.map(({ name }) => name)).toEqual(["Reading room"]);
    expect(store.links["sample-2"]).toBe("sample-2");
  });
});
