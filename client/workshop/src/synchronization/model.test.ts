import { describe, expect, it } from "vitest";
import {
  applySyncAction,
  createSyncStore,
  emailCode,
  linkedRemote,
  openSyncPage,
  personalAccount,
  recoveryKey,
  syncedWorkspaces,
  workAccount,
  type SyncAction,
  type SyncMode,
} from "./model";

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
    manage({ type: "confirm", confirmation: { kind: "delete-account" } });
    manage({ type: "accept-confirm" });
    expect(page.workspaceId).toBe(fieldNotes.id);
    expect(account.step).toBe("delete-account-code");
    expect(store.accounts).toEqual([personalAccount, workAccount]);
    manage({ type: "verify-code", code: emailCode });
    manage({ type: "accept-confirm" });
    expect(store.accounts).toEqual([workAccount]);
    expect(store.remotes.map(({ name }) => name)).toEqual(["Reading room"]);
    expect(store.links["sample-2"]).toBe("sample-2");
  });
});
