import { invoke } from "@tauri-apps/api/core";
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import SyncChooserManagement from "./SyncChooserManagement.vue";
import SyncManagementSettings from "./SyncManagementSettings.vue";
import SyncRestartSettings from "./SyncRestartSettings.vue";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const native = vi.mocked(invoke);
const email = "alex@example.test";
const scope = "garden-window";
const saved = { kind: "savedAccounts", emails: [email] };
const operation = { id: [4, 9], intent: { kind: "delete" } };
const pending = { kind: "pending", operation };
const committed = {
  kind: "resolved",
  operation,
  outcome: { kind: "committed" },
};
const expired = {
  kind: "resolved",
  operation,
  outcome: { kind: "rejected", reason: "unusableProof" },
};
const challenge = {
  kind: "deletionCode",
  challengeId: "challenge",
  expiresAt: 2000000000,
};
const remove = "Delete online copy";
const attachTo = document.body;

enableAutoUnmount(afterEach);
beforeEach(() => {
  native.mockReset();
  Reflect.set(globalThis, "__SITUATE_LOCALIZATION_KEYS__", false);
});

function replies(...values: unknown[]) {
  for (const value of values) native.mockResolvedValueOnce(value);
}

function delayReply() {
  let finish!: (reply: unknown) => void;
  native.mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  return finish;
}

function button(label: string) {
  const root = document.querySelector("dialog[open]") ?? document;
  const match = [...root.querySelectorAll("button")].find(
    (b) => (b.getAttribute("aria-label") ?? b.textContent.trim()) === label,
  );
  if (!match)
    throw new Error(
      `Missing button: ${label}. Found: ${document.body.textContent}`,
    );
  return match;
}

async function click(label: string) {
  button(label).click();
  await flushPromises();
}

async function dismiss(message: string) {
  expect(
    document.querySelector('dialog[open] [role="alert"]')?.textContent,
  ).toContain(message);
  await click("Dismiss");
}

function expectManagement(request: object) {
  expect(invoke).toHaveBeenLastCalledWith("workspace_sync_management", {
    scope,
    request,
  });
}

async function settings() {
  const view = mount(SyncManagementSettings, {
    attachTo,
    props: { scope, workspaceName: "Garden" },
  });
  await flushPromises();
  return view;
}

describe("Online copy deletion", () => {
  it("requires a separate confirmation after correcting the code and recovers a lost reply without deleting twice", async () => {
    replies(saved, { kind: "idle" }, challenge);
    const view = await settings();
    await click(remove);
    expect(view.get("dialog").text()).toContain("Garden");
    expect(view.get("dialog").text()).toContain("Sync ends");
    await click("Continue to verification");
    expectManagement({ action: "startDeletion", email });
    const code = view.get("input");
    expect(document.activeElement).toBe(code.element);
    expect(view.get("dialog").text()).toContain(email);
    await code.setValue("12345");
    await click("Verify code");
    expectManagement({ action: "startDeletion", email });
    native.mockRejectedValueOnce("rejected");
    await code.setValue("123456");
    await click("Verify code");
    expect(view.get("dialog").text()).toContain("code wasn’t accepted");
    await code.setValue("012345");
    expect(view.text()).not.toContain("code wasn’t accepted");
    replies({ kind: "deletionVerified", confirmationId: "verified" });
    await click("Verify code");
    expectManagement({
      action: "verifyDeletionCode",
      email,
      challengeId: "challenge",
      code: "012345",
    });
    expect(view.get("dialog h2").text()).toBe("Delete online copy?");
    native.mockRejectedValueOnce(new Error());
    await click(remove);
    expectManagement({
      action: "confirmDeletion",
      email,
      confirmationId: "verified",
    });
    await dismiss("Couldn’t confirm the change");
    expect(view.emitted("deleted")).toBeUndefined();
    expect(view.text()).not.toContain(remove);
    replies(pending, committed, { kind: "acknowledged" });
    await click("Check outcome");
    expectManagement({ action: "lookup", email });
    expect(view.text()).toContain("Deletion is not confirmed");
    await click("Retry the change");
    expectManagement({ action: "retryOriginal", email, operationId: [4, 9] });
    expect(view.emitted("deleted")).toHaveLength(1);
    await click("Done");
    expectManagement({ action: "acknowledge", email, operationId: [4, 9] });
    expect(view.text()).toContain("Online copy deleted");
    expect(view.text()).not.toContain(remove);
  });

  it("keeps the online copy when the service rejects a verified deletion", async () => {
    replies(
      saved,
      { kind: "idle" },
      challenge,
      { kind: "deletionVerified", confirmationId: "confirmed" },
      {
        kind: "resolved",
        operation,
        outcome: { kind: "rejected", reason: "capacity" },
      },
    );
    const view = await settings();
    await click(remove);
    await click("Continue to verification");
    await view.get("input").setValue("012345");
    await click("Verify code");
    await click(remove);
    await dismiss("couldn’t accept this request");
    expect(view.emitted("deleted")).toBeUndefined();
    expect(view.text()).toContain("Done");
    expect(view.text()).not.toContain("Online copy deleted");
  });

  it("keeps a rejected operation for explicit review until acknowledgement succeeds", async () => {
    replies(saved, expired, expired);
    const view = await settings();
    expect(view.find("dialog").exists()).toBe(false);
    await click("Check outcome");
    await dismiss("Verify with a new email code");
    native.mockRejectedValueOnce("busy");
    await click("Done");
    await dismiss("Another sync action");
    expect(view.text()).not.toContain(remove);
    replies({ kind: "acknowledged" });
    await click("Done");
    expect(view.text()).toContain(remove);
    expect(view.emitted("deleted")).toBeUndefined();
  });

  it("does not choose between ambiguous accounts and lets the user reconnect after expiry", async () => {
    replies({ ...saved, emails: [email, "other@example.test"] });
    const view = await settings();
    expect(view.text()).toContain("Online copy unavailable");
    native
      .mockRejectedValueOnce("invalidIntent")
      .mockRejectedValueOnce("sessionExpired");
    await click("Check again");
    await dismiss("Couldn’t confirm the selected copy");
    await click("Check again");
    replies({ ...saved, emails: [] }, saved, { kind: "idle" });
    await click("Sign in to manage the online copy");
    await click("Close");
    await click("Sign in to manage the online copy");
    expectManagement({ action: "lookup", email });
    expect(view.text()).toContain(remove);
  });

  it("returns focus on cancellation and retains the challenge when native cancellation fails", async () => {
    replies(saved, { kind: "idle" }, challenge);
    const view = await settings();
    const entry = button(remove);
    await click(remove);
    await view.get("dialog").trigger("cancel");
    await flushPromises();
    expect(document.activeElement).toBe(entry);
    expectManagement({ action: "lookup", email });
    await click(remove);
    await click("Continue to verification");
    native.mockRejectedValueOnce(new Error());
    await click("Cancel");
    await dismiss("Couldn’t confirm cancellation");
    expect(view.get("dialog").text()).toContain("Verify online copy deletion");
    replies({ kind: "cancelled" });
    await click("Cancel");
    expectManagement({ action: "cancel", id: "challenge" });
    expect(document.activeElement).toBe(entry);
  });

  it("revokes both the open challenge and a verification token issued after leaving settings", async () => {
    replies(saved, { kind: "idle" }, challenge);
    const view = await settings();
    await click(remove);
    await click("Continue to verification");
    const verification = delayReply();
    await view.get("input").setValue("012345");
    await click("Verify code");
    expect(button("Cancel").disabled).toBe(true);
    replies({ kind: "cancelled" }, { kind: "cancelled" });
    view.unmount();
    expectManagement({ action: "cancel", id: "challenge" });
    verification({ kind: "deletionVerified", confirmationId: "late" });
    await flushPromises();
    expectManagement({ action: "cancel", id: "late" });
  });
});

const owner = { account: "owner", device: "desktop" };
const catalog = {
  kind: "catalog",
  owner,
  copies: ["a"],
  workspaceNames: { a: "Garden" },
  next: null,
};
const clear = { kind: "noPendingDeletion" };
function expectChooser(request: object) {
  expect(invoke).toHaveBeenLastCalledWith("sync_chooser_management", {
    request,
  });
}
async function chooser() {
  const view = mount(SyncChooserManagement, { attachTo });
  await flushPromises();
  return view;
}

describe("Managing copies from the workspace chooser", () => {
  it("merges overlapping pages and offers a download bound to the selected copy before deletion", async () => {
    replies(
      saved,
      { ...catalog, next: "cursor" },
      clear,
      { ...catalog, copies: ["a", "b"], workspaceNames: { b: "Orchard" } },
      { kind: "idle" },
    );
    const view = await chooser();
    await click("Show more workspaces");
    expectChooser({ action: "catalog", email, owner, after: "cursor" });
    expect(view.findAll("li").map((item) => item.text())).toEqual([
      expect.stringContaining("Garden"),
      expect.stringContaining("Orchard"),
    ]);
    await click("Manage Orchard");
    expectChooser({
      action: "manage",
      owner,
      copyId: "b",
      request: { action: "lookup", email },
    });
    await click(remove);
    const beforeDownload = native.mock.calls.length;
    await click("Download a copy first");
    expect(native).toHaveBeenCalledTimes(beforeDownload);
    expect(view.emitted("download")).toEqual([
      [{ ...owner, email, copy: "b", name: "Orchard" }],
    ]);
    expect(view.find("dialog").exists()).toBe(false);
    replies(clear);
    await click("Back to synced workspaces");
    expectChooser({ action: "checkDeletion", email, owner });
    await click("Manage account");
    expect(view.emitted("account")).toEqual([[email]]);
    await click("Close");
    expect(view.emitted("close")).toHaveLength(1);
  });

  it("removes a copy only after a pending deletion commits and acknowledges that operation", async () => {
    const deletion = { kind: "deletion", copyId: "a", outcome: pending };
    replies(
      saved,
      catalog,
      deletion,
      { ...deletion, outcome: committed },
      { kind: "acknowledged" },
    );
    const view = await chooser();
    expect(view.get("li").text()).toContain("Garden");
    expect(view.text()).toContain("Deletion is not confirmed");
    await click("Check outcome");
    expect(view.text()).toContain("Online copy deleted");
    expect(view.text()).toContain("No synced workspaces");
    await click("Done");
    expectChooser({
      action: "acknowledgeDeletion",
      email,
      owner,
      operationId: [4, 9],
    });
    expect(view.text()).not.toContain("Last deletion request");
  });

  it("preserves rejected copies and refuses a catalog in place of a copy lookup", async () => {
    replies(
      saved,
      catalog,
      { kind: "deletion", copyId: "a", outcome: expired },
      catalog,
      pending,
      committed,
      clear,
    );
    const view = await chooser();
    await dismiss("Verify with a new email code");
    await click("Manage Garden");
    await dismiss("Couldn’t check the online copy");
    expect(view.text()).not.toContain(remove);
    await click("Check outcome");
    expect(view.text()).not.toContain("Retry the change");
    await click("Check outcome");
    await click("Back to synced workspaces");
    expect(view.text()).toContain("No synced workspaces");
  });

  it("clears the previous owner's catalog when a different sign-in expires", async () => {
    const other = "other@example.test";
    replies({ ...saved, emails: [] }, saved, catalog, clear, {
      ...saved,
      emails: [email, other],
    });
    const view = await chooser();
    await click("Sign in to Situate");
    await click("Choose a sign-in");
    native.mockRejectedValueOnce("sessionExpired");
    await click(other);
    expectChooser({ action: "catalog", email: other });
    await dismiss("Sign in again");
    expect(view.text()).not.toContain("Garden");
    expect(view.text()).toContain("Sign in to Situate");
  });
});

const preview = {
  kind: "preview",
  folder: "/example/Garden",
  copy: "a",
  preview: "review",
};
const successor = "new-copy";
const paused = { kind: "resumeUpload", successor };
const ready = { kind: "readyForCode", successor };
const sent = { kind: "codeRequested", successor };
const verified = { kind: "readyToReplace", successor, confirmation: "replace" };
function expectRestart(request: object) {
  expect(invoke).toHaveBeenLastCalledWith("workspace_sync_restart", {
    scope,
    request,
  });
}
async function restart() {
  const view = mount(SyncRestartSettings, { attachTo, props: { scope } });
  view.vm.begin();
  await flushPromises();
  return view;
}

describe("Restarting synchronization from a local copy", () => {
  it("requires saving the key, a fresh code and a separate replacement decision", async () => {
    replies(preview, saved, {
      kind: "recoveryKey",
      successor,
      key: "sample-key",
      confirmation: "save",
    });
    const view = await restart();
    expect(view.get("dd").text()).toBe("/example/Garden");
    expect(view.text()).toContain("won’t be recovered");
    await click("Continue");
    expectRestart({ action: "prepare", email, preview: "review" });
    expect(view.get("code").text()).toBe("sample-key");
    expect(button("Start upload").disabled).toBe(true);
    await view.get('input[type="checkbox"]').setValue(true);
    const upload = delayReply();
    await click("Start upload");
    expectRestart({ action: "confirmSaved", email, confirmation: "save" });
    expect(view.text()).not.toContain("sample-key");
    expect(view.text()).toContain("Uploading the new copy");
    upload(ready);
    await flushPromises();
    replies(sent);
    await click("Send restart code");
    expectRestart({ action: "sendCode", email });
    native.mockRejectedValueOnce("rejected");
    await view.get("input").setValue("123456");
    await click("Verify code");
    await dismiss("Couldn’t verify the code");
    expect(view.get("input").element.value).toBe("");
    replies(verified, { kind: "rebound", successor });
    await view.get("input").setValue("023456");
    await click("Verify code");
    expectRestart({ action: "verifyCode", email, code: "023456" });
    expect(view.get("dd").text()).toBe("/example/Garden");
    await click("Replace online copy");
    expectRestart({
      action: "confirmReplacement",
      email,
      confirmation: "replace",
    });
    expect(view.get('[role="status"]').text()).toContain(
      "Synchronization restarted",
    );
  });

  it("keeps a paused upload on sign-in cancellation and discards a cancelled verification", async () => {
    replies(
      preview,
      saved,
      paused,
      { ...saved, emails: [] },
      saved,
      ready,
      sent,
      { kind: "cancelled" },
    );
    const view = await restart();
    await click("Continue");
    await click("Resume upload");
    await click("Close");
    expect(view.text()).toContain("upload paused");
    await click("Resume upload");
    expectRestart({ action: "resume", email });
    await click("Send restart code");
    await view.get("input").setValue("654321");
    await click("Cancel");
    expectRestart({ action: "cancelPreview" });
    expect(view.text()).toContain("upload is ready");
    replies(sent, { kind: "cancelled" });
    await click("Send restart code");
    expect(view.get("input").element.value).toBe("");
    view.unmount();
    expectRestart({ action: "cancelPreview" });
  });

  it("checks an uncertain replacement before an explicit retry and allows a new review if the original survived", async () => {
    replies(preview, saved, paused, saved, ready, sent, verified);
    const view = await restart();
    await click("Continue");
    await click("Resume upload");
    await click("Send restart code");
    await view.get("input").setValue("123456");
    await click("Verify code");
    native.mockRejectedValueOnce(new Error());
    await click("Replace online copy");
    await dismiss("Couldn’t confirm whether");
    expect(view.text()).toContain("Keep both recovery keys");
    replies(
      saved,
      { kind: "cutoverUnconfirmed" },
      saved,
      { kind: "originalRetained" },
      preview,
      { kind: "cancelled" },
    );
    await click("Check result");
    expectRestart({ action: "resume", email });
    await dismiss("Couldn’t confirm whether");
    await click("Retry replacing the online copy");
    expectRestart({ action: "retryOriginal", email });
    expect(view.text()).toContain("didn’t replace the online copy");
    await click("Restart sync from a local copy");
    expectRestart({ action: "preview" });
    await view.get("dialog").trigger("cancel");
    await flushPromises();
    expectRestart({ action: "cancelPreview" });
    expect(view.emitted("return")).toHaveLength(1);
  });

  it("rejects an unexpected preview response and releases a late preview after navigation", async () => {
    replies(ready);
    const view = await restart();
    expect(view.vm.canBegin).toBe(false);
    await dismiss("Couldn’t check which synced workspace");
    expect(view.vm.canBegin).toBe(true);
    const late = delayReply();
    view.vm.begin();
    view.unmount();
    replies({ kind: "cancelled" });
    late(preview);
    await flushPromises();
    expectRestart({ action: "cancelPreview" });
  });
});
