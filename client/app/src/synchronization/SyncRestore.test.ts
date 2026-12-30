import { invoke } from "@tauri-apps/api/core";
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import SyncPairingApprover from "./SyncPairingApprover.vue";
import SyncRestore from "./SyncRestore.vue";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
  Channel: class {
    constructor(public onmessage: (percent: number) => void) {}
  },
}));
const native = vi.mocked(invoke);
const email = "reader@example.test";
const owner = { account: "account", device: "tablet" };
const selected = { ...owner, copy: "notes" };
const initialAccount = { ...selected, email, name: "Notes" };
const saved = { kind: "savedAccounts", emails: [email] };
const catalog = {
  kind: "catalog",
  ...owner,
  copies: ["notes"],
  workspaceNames: { notes: "Notes" },
  approvingDevices: { notes: ["desktop"] },
  deviceNames: { desktop: "Study PC" },
  next: null,
};
const locked = { kind: "access", unlocked: false };
const folder = { id: "parent", display: "/Documents/" };
const started = { kind: "started", attempt: "session", request: [1] };
const comparing = { kind: "comparing", code: "012 345" };

enableAutoUnmount(afterEach);
beforeEach(() => {
  native.mockReset();
  Reflect.set(globalThis, "__SITUATE_LOCALIZATION_KEYS__", false);
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
});
afterEach(() => {
  vi.useRealTimers();
  Reflect.set(globalThis, "__SITUATE_LOCALIZATION_KEYS__", true);
});

function pendingReply() {
  let finish!: (value: unknown) => void;
  native.mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  return async (reply: unknown) => {
    finish(reply);
    await flushPromises();
  };
}

function button(label: string) {
  const match = [...document.querySelectorAll("button")].find(
    (item) =>
      (item.getAttribute("aria-label") ?? item.textContent.trim()) === label,
  );
  if (!match) throw new Error(`Missing button: ${label}`);
  return match;
}
async function click(label: string) {
  button(label).click();
  await flushPromises();
}
function restore() {
  return mount(SyncRestore, {
    attachTo: document.body,
    props: { initialAccount },
  });
}

describe("workspace restore", () => {
  it("keeps earlier workspaces and their devices when loading more copies", async () => {
    native
      .mockResolvedValueOnce(saved)
      .mockResolvedValueOnce({ ...catalog, next: "page2" });
    const view = mount(SyncRestore, { attachTo: document.body });
    await flushPromises();
    native.mockResolvedValueOnce({
      ...catalog,
      copies: ["other"],
      workspaceNames: { other: "Garden" },
      approvingDevices: {},
      deviceNames: {},
    });
    await click("Show more workspaces");
    expect(native).toHaveBeenLastCalledWith("sync_restore", {
      request: { action: "catalog", email, ...owner, after: "page2" },
    });
    expect(view.get("ul").text()).toContain("Garden");
    native.mockResolvedValueOnce(locked);
    await click("Select workspace Notes");
    expect(native).toHaveBeenLastCalledWith("sync_restore", {
      request: { action: "access", email, selected },
    });
    expect(view.get("select").text()).toContain("Study PC");
    await click("Use recovery key");
    await click("Back");
    expect(view.find("select").exists()).toBe(true);
    await click("Back");
    expect(view.findAll("li").map((item) => item.text())).toEqual([
      expect.stringContaining("Notes"),
      expect.stringContaining("Garden"),
    ]);
    await click("Back to workspaces");
    expect(view.emitted("close")).toHaveLength(1);
  });

  it("retries a failed catalog with the original account and allows switching accounts", async () => {
    native.mockRejectedValueOnce(new Error());
    const view = mount(SyncRestore, {
      attachTo: document.body,
      props: { initialAccount: { ...owner, email } },
    });
    await flushPromises();
    expect(view.get('[role="alert"]').text()).toContain("Couldn’t continue");
    await click("Dismiss");
    native.mockResolvedValueOnce({ ...catalog, copies: [] });
    await click("Retry");
    expect(native).toHaveBeenLastCalledWith("sync_restore", {
      request: { action: "catalog", ...owner, email },
    });
    expect(view.text()).toContain("No synced workspaces");
    native.mockResolvedValueOnce(saved);
    await click("Change account");
    expect(view.get("dialog").text()).toContain(email);
  });

  it.each([{ account: "another" }, { device: "another" }])(
    "blocks a direct restore if the catalog owner changes: %j",
    async (change) => {
      native
        .mockResolvedValueOnce(locked)
        .mockResolvedValueOnce({ ...catalog, ...change });
      const view = restore();
      await flushPromises();
      expect(view.get('[role="alert"]').text()).toContain("Sign in again");
      expect(view.find("select").exists()).toBe(false);
      native.mockResolvedValueOnce(saved);
      await click("Sign in to Situate");
      expect(view.get("dialog").text()).toContain(email);
    },
  );

  it("does not offer unlock for a copy removed from the catalog", async () => {
    native
      .mockResolvedValueOnce(locked)
      .mockResolvedValueOnce({ ...catalog, copies: [] });
    const view = restore();
    await flushPromises();
    expect(view.get('[role="alert"]').text()).toContain(
      "Couldn’t confirm the selected copy",
    );
    await click("Dismiss");
    await click("Back");
    expect(view.emitted("close")).toHaveLength(1);
  });

  it("distinguishes an inconclusive approval check from a rejected request", async () => {
    native.mockResolvedValueOnce({ kind: "approvalPending" });
    const view = restore();
    await flushPromises();
    native.mockRejectedValueOnce("syncRestore.approvalCheckDenied");
    await click("Check approval");
    expect(view.get('[role="alert"]').text()).toContain("permission");
    await click("Dismiss");
    expect(document.activeElement).toBe(button("Check approval"));
    native.mockRejectedValueOnce("syncRestore.approvalRejected");
    await click("Check approval");
    expect(view.get('[role="alert"]').text()).toContain("didn’t grant access");
    await click("Dismiss");
    expect(document.activeElement).toBe(button("Retry"));
    expect(view.find("form").exists()).toBe(false);
  });

  it("clears submitted keys immediately and keeps a rejection beside the field until corrected", async () => {
    native
      .mockResolvedValueOnce(locked)
      .mockResolvedValueOnce({ ...catalog, approvingDevices: {} });
    const view = restore();
    await flushPromises();
    await click("Use recovery key");
    const key = view.get('input[type="password"]');
    await key.setValue("wrong");
    native.mockRejectedValueOnce("syncRestore.keyRejected");
    await click("Unlock");
    expect(view.text()).toContain("This key couldn’t unlock");
    expect(document.activeElement).toBe(key.element);
    await key.setValue("correct");
    expect(view.text()).not.toContain("This key couldn’t unlock");
    const unlock = pendingReply();
    await click("Unlock");
    expect(native).toHaveBeenLastCalledWith("sync_restore", {
      request: { action: "unlock", email, selected, key: "correct" },
    });
    expect(view.get("input").element.value).toBe("");
    expect(button("Unlock").disabled).toBe(true);
    native.mockResolvedValueOnce(null);
    await unlock({ kind: "access", unlocked: true });
    expect(button("Download and open").disabled).toBe(true);
    native.mockResolvedValueOnce(folder);
    await click("Choose…");
    expect(native).toHaveBeenLastCalledWith("workspace_parent", { pick: true });
    expect(view.text()).toContain("/Documents/Notes");
  });

  it.each([
    ["ios-documents:", "ios-documents:Archive"],
    ["ios-documents:Notes", "ios-documents:Notes/Archive"],
  ])(
    "confirms a container-relative download under %s",
    async (id, destination) => {
      native
        .mockResolvedValueOnce({ kind: "access", unlocked: true })
        .mockResolvedValueOnce({ ...folder, id });
      const view = restore();
      await flushPromises();
      await view.get("input").setValue("Archive");
      native.mockResolvedValueOnce({ kind: "opened" });
      await click("Download and open");
      expect(native).toHaveBeenLastCalledWith("sync_restore", {
        progress: expect.anything(),
        request: {
          action: "download",
          email,
          selected,
          parent: id,
          name: "Archive",
          destination,
        },
      });
    },
  );

  it("confirms exactly the visible Windows path and keeps the selected parent ID", async () => {
    const id = String.raw`path:\\?\C:\Users\Test\Documents`;
    const display = String.raw`C:\Users\Test\Documents`;
    const destination = String.raw`C:\Users\Test\Documents\Notes`;
    native
      .mockResolvedValueOnce({ kind: "access", unlocked: true })
      .mockResolvedValueOnce({ id, display });
    const view = restore();
    await flushPromises();
    expect(view.get(".restore-path p").text()).toBe(destination);
    native.mockResolvedValueOnce({ kind: "opened" });
    await click("Download and open");
    expect(native).toHaveBeenLastCalledWith("sync_restore", {
      progress: expect.anything(),
      request: {
        action: "download",
        email,
        selected,
        parent: id,
        name: "Notes",
        destination,
      },
    });
  });

  it("preserves the destination after cancellation or failure and opens only on confirmed download", async () => {
    native
      .mockResolvedValueOnce({ kind: "access", unlocked: true })
      .mockResolvedValueOnce(folder);
    const view = restore();
    await flushPromises();
    native.mockResolvedValueOnce(null);
    await click("Choose…");
    expect(document.activeElement).toBe(button("Choose…"));
    await view.get("input").setValue("CON");
    await click("Download and open");
    expect(view.get("input").attributes("aria-invalid")).toBe("true");
    expect(native).toHaveBeenCalledTimes(3);
    await view.get("input").setValue("Archive");
    const download = pendingReply();
    await click("Download and open");
    expect(native).toHaveBeenLastCalledWith("sync_restore", {
      progress: expect.anything(),
      request: {
        action: "download",
        email,
        selected,
        parent: "parent",
        name: "Archive",
        destination: "/Documents/Archive",
      },
    });
    expect(view.text()).toContain("Downloading workspace");
    const bar = () =>
      view.get('[role="progressbar"]').attributes("aria-valuenow");
    expect(bar()).toBeUndefined();
    const { progress } = native.mock.lastCall![1] as {
      progress: { onmessage: (percent: number) => void };
    };
    progress.onmessage(37);
    await flushPromises();
    expect(view.text()).toContain("37%");
    expect(bar()).toBe("37");
    progress.onmessage(100);
    await flushPromises();
    expect(view.text()).toContain("Opening workspace");
    expect(bar()).toBe("100");
    expect(view.emitted("opened")).toBeUndefined();
    await download({ kind: "access", unlocked: true });
    expect(view.get('[role="alert"]').text()).toContain("Couldn’t continue");
    expect(view.emitted("opened")).toBeUndefined();
    await click("Dismiss");
    expect(document.activeElement).toBe(button("Download and open"));
    expect(view.text()).toContain("/Documents/Archive");
    const retry = pendingReply();
    await click("Download and open");
    progress.onmessage(99);
    await flushPromises();
    expect(bar()).toBeUndefined();
    await retry({ kind: "opened" });
    expect(view.emitted("opened")).toHaveLength(1);
  });
});

async function requestDevice() {
  native
    .mockResolvedValueOnce(locked)
    .mockResolvedValueOnce({ ...catalog, copies: ["other"], next: "more" })
    .mockResolvedValueOnce(catalog);
  const view = restore();
  await flushPromises();
  expect(native).toHaveBeenLastCalledWith("sync_restore", {
    request: { action: "catalog", ...owner, email, after: "more" },
  });
  expect(button("Send device request").disabled).toBe(true);
  await view.get("select").setValue("desktop");
  native.mockResolvedValueOnce(started);
  await click("Send device request");
  return view;
}
function expectAttempt(action: string) {
  expect(native).toHaveBeenLastCalledWith("sync_pairing", {
    request: { action, attempt: "session" },
  });
}

describe("requesting access", () => {
  it("requires matching codes and admission before offering a destination", async () => {
    const view = await requestDevice();
    expect(native).toHaveBeenLastCalledWith("sync_pairing", {
      request: { action: "start", email, selected, approver: "desktop" },
    });
    expect(view.text()).toContain("On Study PC");
    native
      .mockResolvedValueOnce({ kind: "waitingForCode" })
      .mockResolvedValueOnce(comparing);
    await vi.advanceTimersByTimeAsync(1400);
    expectAttempt("poll");
    expect(document.activeElement).toBe(view.get("h3").element);
    expect(view.get('code[dir="ltr"]').text()).toBe("012 345");
    native.mockResolvedValueOnce({ kind: "waitingForPeer" });
    await click("Codes match");
    expectAttempt("confirmMatch");
    expect(view.find("code").exists()).toBe(false);
    expect(view.find("form").exists()).toBe(false);
    native
      .mockResolvedValueOnce({ kind: "admitted" })
      .mockResolvedValueOnce(folder);
    await vi.advanceTimersByTimeAsync(700);
    expect(native).toHaveBeenLastCalledWith("workspace_parent", {
      pick: false,
    });
    expect(view.text()).toContain("/Documents/Notes");
  });

  it("declines mismatched codes without admitting the device", async () => {
    const view = await requestDevice();
    native.mockResolvedValueOnce(comparing);
    await vi.advanceTimersByTimeAsync(700);
    native.mockResolvedValueOnce({ kind: "declined" });
    await click("Codes don’t match");
    expectAttempt("decline");
    expect(view.find("code").exists()).toBe(false);
    expect(view.find("select").exists()).toBe(true);
  });

  it("waits for an in-flight poll before cancelling and rejects an approver-only result", async () => {
    const view = await requestDevice();
    const poll = pendingReply();
    await vi.advanceTimersByTimeAsync(700);
    await click("Cancel request");
    expectAttempt("poll");
    native.mockResolvedValueOnce({ kind: "closed" });
    await poll({ kind: "grantSent" });
    expectAttempt("close");
    expect(view.get('[role="alert"]').text()).toContain(
      "Couldn’t continue device approval",
    );
    await click("Dismiss");
    expect(view.find("select").exists()).toBe(true);
  });

  it("keeps a busy request cancellable and stops polling after cancellation", async () => {
    const view = await requestDevice();
    native.mockResolvedValueOnce({ kind: "accountBusy" });
    await vi.advanceTimersByTimeAsync(700);
    expect(view.get('[role="alert"]').text()).toContain("Another sync action");
    await click("Dismiss");
    native.mockResolvedValueOnce({ kind: "declined" });
    await click("Cancel request");
    await vi.advanceTimersByTimeAsync(1400);
    expectAttempt("decline");
    expect(view.find("select").exists()).toBe(true);
  });

  it("closes a pending request when switching to a key and ignores late admission", async () => {
    const view = await requestDevice();
    const poll = pendingReply();
    await vi.advanceTimersByTimeAsync(700);
    native.mockResolvedValueOnce({ kind: "closed" });
    await click("Use recovery key");
    expectAttempt("close");
    await poll({ kind: "admitted" });
    await vi.advanceTimersByTimeAsync(1400);
    expectAttempt("close");
    expect(view.find('input[type="password"]').exists()).toBe(true);
  });
});

const offer = { attempt: [2], requester: "phone" };
const offers = {
  kind: "offers",
  offers: [offer],
  deviceNames: { phone: "Phone" },
  next: null,
};
const props = { scope: "local", workspace: "Notes" };
async function reviewRequests() {
  native
    .mockResolvedValueOnce({
      kind: "references",
      copy: "notes",
      device: "desktop",
    })
    .mockResolvedValueOnce(saved);
  const view = mount(SyncPairingApprover, { attachTo: document.body, props });
  await flushPromises();
  return view;
}

describe("approving access", () => {
  it("reports unavailable references without offering approval", async () => {
    native.mockRejectedValueOnce("syncPairing.referencesBusy");
    const view = mount(SyncPairingApprover, { attachTo: document.body, props });
    await flushPromises();
    expect(native).toHaveBeenCalledWith("sync_pairing", {
      request: { action: "references", scope: "local" },
    });
    expect(view.get('[role="alert"]').text()).toContain(
      "Reopen Synchronization settings",
    );
    expect(view.find("section").exists()).toBe(false);
  });

  it("joins the selected page, retries account contention, and reports only a confirmed grant", async () => {
    const view = await reviewRequests();
    native.mockResolvedValueOnce({
      ...offers,
      offers: [{ attempt: [1], requester: "tablet" }],
      deviceNames: { tablet: "Tablet" },
      next: [9],
    });
    await click("Review device requests");
    native.mockResolvedValueOnce(offers);
    await click("Show more requests");
    expect(native).toHaveBeenLastCalledWith("sync_pairing", {
      request: { action: "inbox", scope: "local", email, after: [9] },
    });
    expect(view.get("ul").text()).toContain("Tablet");
    native
      .mockResolvedValueOnce({ kind: "accountBusy" })
      .mockResolvedValueOnce(started);
    await click("Review request from Phone");
    await vi.advanceTimersByTimeAsync(250);
    expect(native).toHaveBeenLastCalledWith("sync_pairing", {
      request: {
        action: "join",
        scope: "local",
        email,
        offer: [2],
        after: [9],
      },
    });
    native.mockResolvedValueOnce(comparing);
    await vi.advanceTimersByTimeAsync(700);
    expect(view.get("code").text()).toBe("012 345");
    expect(view.text()).toContain("Notes");
    native.mockResolvedValueOnce({ kind: "waitingForPeer" });
    await click("Approve: codes match");
    expectAttempt("confirmMatch");
    expect(view.text()).not.toContain("Approval sent");
    native.mockResolvedValueOnce({ kind: "grantSent" });
    await vi.advanceTimersByTimeAsync(700);
    expect(view.get('[role="status"]').text()).toContain("Approval sent");
    await click("Close");
    expect(document.activeElement).toBe(button("Review device requests"));
  });

  it("retains an empty inbox after a failed refresh and declines an active request on Escape", async () => {
    const view = await reviewRequests();
    native.mockResolvedValueOnce({ ...offers, offers: [] });
    await click("Review device requests");
    expect(view.text()).toContain("No device requests");
    native.mockRejectedValueOnce("syncPairing.failed");
    await click("Check for requests");
    expect(view.get('[role="alert"]').text()).toContain("Couldn’t continue");
    await click("Dismiss");
    native.mockResolvedValueOnce(offers);
    await click("Check for requests");
    native.mockResolvedValueOnce(started);
    await click("Review request from Phone");
    native.mockResolvedValueOnce({ kind: "declined" });
    await view.get("dialog").trigger("cancel");
    await flushPromises();
    expectAttempt("decline");
    expect(view.get('[role="status"]').text()).toContain(
      "request was declined",
    );
  });

  it("discards a late join after closing the review", async () => {
    const view = await reviewRequests();
    native.mockResolvedValueOnce(offers);
    await click("Review device requests");
    const join = pendingReply();
    await click("Review request from Phone");
    await click("Close");
    native.mockResolvedValueOnce({ kind: "closed" });
    await join(started);
    await vi.advanceTimersByTimeAsync(700);
    expectAttempt("close");
    expect(view.find("dialog").exists()).toBe(false);
    expect(button("Review device requests").disabled).toBe(false);
  });

  it("returns to the offers when the account stays busy past the join deadline", async () => {
    const view = await reviewRequests();
    native.mockResolvedValueOnce(offers);
    await click("Review device requests");
    native.mockResolvedValue({ kind: "accountBusy" });
    await click("Review request from Phone");
    await vi.advanceTimersByTimeAsync(30000);
    expect(view.get('[role="alert"]').text()).toContain("Another sync action");
    await click("Dismiss");
    expect(button("Review request from Phone").disabled).toBe(false);
  });
});
