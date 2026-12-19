import { invoke } from "@tauri-apps/api/core";
import {
  enableAutoUnmount,
  flushPromises,
  mount,
  type VueWrapper,
} from "@vue/test-utils";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import SyncAccountSettings from "./SyncAccountSettings.vue";
import SyncAccountDeletion from "./SyncAccountDeletion.vue";
import SyncSessions from "./SyncSessions.vue";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const native = vi.mocked(invoke);
const email = "reader@example.test";
const scope = "notes";
const saved = { kind: "savedAccounts", emails: [email] };
const empty = { kind: "savedAccounts", emails: [] };
const flow = "delete-reader";
const review = {
  kind: "review",
  flow,
  account: "reader",
  device: "desktop",
  copies: ["a"],
  workspaceNames: { a: "Garden" },
};

enableAutoUnmount(afterEach);
beforeEach(() => {
  native.mockReset();
  vi.stubGlobal("__SITUATE_LOCALIZATION_KEYS__", false);
});
afterEach(() => {
  vi.unstubAllGlobals();
});

async function click(view: VueWrapper, label: string, selector = "button") {
  await view
    .findAll(selector)
    .find((button) => button.text() === label)!
    .trigger("click");
  await flushPromises();
}
function alert(view: VueWrapper) {
  return view.get('[role="alert"]').text();
}
async function submitCode(view: VueWrapper, code = "012345") {
  await view.get("input").setValue(code);
  await view.get("form").trigger("submit");
  await flushPromises();
}
async function accountAction(label: string) {
  const view = mount(SyncAccountSettings, {
    attachTo: document.body,
    props: { scope, canDownload: true },
  });
  await flushPromises();
  await view.get(`[data-email="${email}"]`).trigger("click");
  await click(view, label, '[role="menuitem"]');
  return view;
}

it("focuses the linked sign-in and opens the last action with ArrowUp", async () => {
  native
    .mockResolvedValueOnce({ ...saved, emails: ["other@example.test", email] })
    .mockResolvedValueOnce(saved);
  const view = mount(SyncAccountSettings, {
    attachTo: document.body,
    props: { focusLinked: true, scope },
  });
  await flushPromises();
  const linked = view.get(`[data-email="${email}"]`);
  expect(document.activeElement).toBe(linked.element);
  await linked.trigger("keydown", { key: "ArrowUp" });
  await flushPromises();
  expect(document.activeElement?.textContent?.trim()).toBe("Delete account");
});

it("retries a failed account lookup and focuses the newly signed-in account", async () => {
  native
    .mockRejectedValueOnce(new Error())
    .mockResolvedValueOnce(empty)
    .mockResolvedValueOnce({ kind: "session", hasSavedSession: true })
    .mockResolvedValueOnce(saved);
  const view = mount(SyncAccountSettings, { attachTo: document.body });
  await flushPromises();
  expect(alert(view)).toContain("check your saved sign-ins");
  await click(view, "Dismiss");
  await click(view, "Check again");
  await click(view, "Sign in");
  await view.get("input").setValue(email);
  await view.get("form").trigger("submit");
  await flushPromises();
  expect(document.activeElement).toBe(
    view.get(`[data-email="${email}"]`).element,
  );
});

it.each(["signedOut", "sessionExpired", "offline"])(
  "refreshes local accounts after %s on this device",
  async (result) => {
    native.mockResolvedValueOnce(saved);
    if (result === "signedOut") native.mockResolvedValueOnce({ kind: result });
    else native.mockRejectedValueOnce({ reason: result });
    native.mockResolvedValueOnce(result === "offline" ? saved : empty);
    const view = await accountAction("Sign out on this device");
    expect(invoke).toHaveBeenNthCalledWith(2, "sync_account", {
      request: { action: "signOut", email },
    });
    if (result === "offline") {
      expect(alert(view)).toContain(
        "could not confirm sign-out on this device",
      );
      await click(view, "Dismiss");
    }
    expect(view.find("li").exists()).toBe(result === "offline");
  },
);

const everywhere = "Sign out on all devices";
it("cancels global sign-out without revoking a session", async () => {
  native.mockResolvedValue(saved);
  const view = await accountAction(everywhere);
  expect(view.get("dialog").text()).toContain(email);
  await click(view, "Cancel");
  expect(view.find("dialog").exists()).toBe(false);
  expect(view.get("li").text()).toContain(email);
  expect(invoke).not.toHaveBeenCalledWith("sync_account", {
    request: { action: "signOutAll", email },
  });
});

it("keeps global sign-out open for retry after an uncertain result", async () => {
  native
    .mockResolvedValueOnce(saved)
    .mockRejectedValueOnce(new Error())
    .mockResolvedValueOnce({ kind: "signedOutAll" })
    .mockResolvedValueOnce(empty);
  const view = await accountAction(everywhere);
  await click(view, everywhere);
  expect(alert(view)).toContain(
    "could not confirm sign-out on all devices. Try again",
  );
  await click(view, "Dismiss");
  await click(view, everywhere);
  expect(invoke).toHaveBeenNthCalledWith(3, "sync_account", {
    request: { action: "signOutAll", email },
  });
  expect(view.find("li").exists()).toBe(false);
});

it.each([
  [false, true, "signed out on all devices, but"],
  [true, true, "or remove the saved sign-in"],
  [true, false, "on all devices. Request a new code"],
] as const)(
  "reports global sign-out before refreshing (expired: %s, cleanup pending: %s)",
  async (expired, credentialCleanupPending, message) => {
    native.mockResolvedValueOnce(saved);
    if (expired)
      native.mockRejectedValueOnce({
        reason: "sessionExpired",
        credentialCleanupPending,
      });
    else
      native.mockResolvedValueOnce({
        kind: "signedOutAll",
        credentialCleanupPending,
      });
    native.mockResolvedValueOnce(empty);
    const view = await accountAction(everywhere);
    await click(view, everywhere);
    expect(alert(view)).toContain(message);
    expect(invoke).toHaveBeenCalledTimes(2);
    await click(view, "Dismiss");
    expect(view.find("li").exists()).toBe(false);
  },
);

describe("account deletion", () => {
  const send = "Continue to verification";
  const remove = "Delete account";
  async function open() {
    const view = mount(SyncAccountDeletion, {
      attachTo: document.body,
      props: { email, scope, canDownload: true },
    });
    await flushPromises();
    return view;
  }
  it("releases the review before handing the selected account to download", async () => {
    native
      .mockResolvedValueOnce(saved)
      .mockResolvedValueOnce(review)
      .mockResolvedValueOnce({ kind: "cancelled" });
    const view = await accountAction(remove);
    expect(view.get("dialog li").text()).toContain("Garden");
    await click(view, "Download a copy first");
    expect(invoke).toHaveBeenLastCalledWith("sync_account_deletion", {
      scope,
      request: { action: "cancel", flow },
    });
    expect(view.emitted("download")).toEqual([
      [{ email, account: "reader", device: "desktop" }],
    ]);
  });
  it("cancels a verified deletion exactly once when the user declines confirmation", async () => {
    native
      .mockResolvedValueOnce(review)
      .mockResolvedValueOnce({ kind: "codeSent" })
      .mockResolvedValueOnce({ kind: "verified" })
      .mockResolvedValueOnce({ kind: "cancelled" });
    const view = await open();
    await click(view, send);
    await submitCode(view);
    expect(view.text()).toContain(remove);
    await click(view, "Cancel");
    expect(view.emitted("close")).toHaveLength(1);
    expect(view.emitted("deleted")).toBeUndefined();
    view.unmount();
    expect(invoke).toHaveBeenCalledTimes(4);
    expect(invoke).toHaveBeenLastCalledWith("sync_account_deletion", {
      scope,
      request: { action: "cancel", flow },
    });
  });
  it("cancels a late review even after the dialog unmounts", async () => {
    let finish!: () => void;
    native
      .mockReturnValueOnce(
        new Promise((resolve) => {
          finish = () => resolve(review);
        }),
      )
      .mockResolvedValueOnce({ kind: "cancelled" });
    const view = await open();
    await view.get("dialog").trigger("cancel");
    expect(view.emitted("close")).toBeUndefined();
    view.unmount();
    finish();
    await flushPromises();
    expect(invoke).toHaveBeenLastCalledWith("sync_account_deletion", {
      scope,
      request: { action: "cancel", flow },
    });
  });
  it("closes after failed review without sending a code", async () => {
    native.mockRejectedValueOnce(new Error());
    const view = await open();
    expect(alert(view)).toContain("Nothing was deleted");
    await click(view, "Dismiss");
    expect(view.emitted("close")).toHaveLength(1);
    expect(invoke).toHaveBeenCalledOnce();
  });
  it("offers retry for delivery failures but closes after failed verification", async () => {
    native
      .mockResolvedValueOnce({ ...review, copies: [] })
      .mockRejectedValueOnce({ reason: "throttled" })
      .mockRejectedValueOnce(new Error())
      .mockResolvedValueOnce({ kind: "codeSent" })
      .mockRejectedValueOnce(new Error())
      .mockResolvedValueOnce({ kind: "cancelled" });
    const view = await open();
    expect(view.text()).toContain("No synced workspaces");
    expect(view.text()).not.toContain("Download a copy first");
    await click(view, send);
    expect(alert(view)).toContain("Wait a little");
    await click(view, "Dismiss");
    await click(view, send);
    expect(alert(view)).toContain("Couldn’t send a code");
    await click(view, "Dismiss");
    await click(view, send);
    await submitCode(view);
    expect(alert(view)).toContain("Couldn’t verify account deletion");
    await click(view, "Dismiss");
    expect(view.emitted("close")).toHaveLength(1);
    expect(view.emitted("deleted")).toBeUndefined();
  });
  it("requires a corrected code and separate confirmation before deleting the reviewed account", async () => {
    native
      .mockResolvedValueOnce(saved)
      .mockResolvedValueOnce(review)
      .mockResolvedValueOnce({ kind: "codeSent" })
      .mockRejectedValueOnce({ reason: "rejected" })
      .mockResolvedValueOnce({ kind: "verified" })
      .mockResolvedValueOnce({
        kind: "deleted",
        credentialCleanupPending: false,
      })
      .mockResolvedValueOnce(empty);
    const view = await accountAction(remove);
    expect(invoke).toHaveBeenLastCalledWith("sync_account_deletion", {
      scope,
      request: { action: "review", email },
    });
    await click(view, send);
    expect(invoke).toHaveBeenLastCalledWith("sync_account_deletion", {
      scope,
      request: { action: "sendCode", flow },
    });
    await submitCode(view, "999999");
    expect(view.text()).toContain("code is incorrect");
    await submitCode(view);
    expect(invoke).toHaveBeenLastCalledWith("sync_account_deletion", {
      scope,
      request: { action: "verifyCode", flow, code: "012345" },
    });
    expect(view.get("dialog li").text()).toContain("Garden");
    await click(view, remove);
    expect(invoke).toHaveBeenNthCalledWith(6, "sync_account_deletion", {
      scope,
      request: { action: "confirm", flow },
    });
    expect(view.get('[role="status"]').text()).toContain(
      `${email} was deleted`,
    );
    expect(view.find("li").exists()).toBe(false);
  });
  it.each([true, false])(
    "distinguishes cleanup from uncertain deletion (confirmed: %s)",
    async (confirmed) => {
      native
        .mockResolvedValueOnce(review)
        .mockResolvedValueOnce({ kind: "codeSent" })
        .mockResolvedValueOnce({ kind: "verified" });
      if (confirmed)
        native.mockResolvedValueOnce({
          kind: "deleted",
          credentialCleanupPending: true,
        });
      else native.mockRejectedValueOnce(new Error());
      const view = await open();
      await click(view, send);
      await submitCode(view);
      await click(view, remove);
      expect(alert(view)).toContain(
        confirmed
          ? "couldn’t clear the saved sign-in"
          : `couldn’t confirm whether ${email} was deleted`,
      );
      expect(view.emitted("deleted")).toBeUndefined();
      await click(view, "Dismiss");
      expect(view.emitted(confirmed ? "deleted" : "close")).toHaveLength(1);
      view.unmount();
      expect(invoke).toHaveBeenCalledTimes(4);
    },
  );
});

describe("signed-in devices", () => {
  const here = { sessionId: "here", hostname: "Laptop", current: true };
  const other = { sessionId: "away", hostname: "Laptop", current: false };
  const both = { kind: "sessions", sessions: [here, other] };
  const remaining = { kind: "sessions", sessions: [here] };
  async function open() {
    const view = mount(SyncSessions, {
      attachTo: document.body,
      props: { email },
    });
    await flushPromises();
    return view;
  }
  async function signOut() {
    const view = await open();
    await click(view, "Sign out", "li button");
    await click(view, "Sign out", "button:not(li button)");
    return view;
  }
  it("distinguishes duplicate names, protects this device and returns focus on cancel", async () => {
    native
      .mockResolvedValueOnce(saved)
      .mockResolvedValueOnce(both)
      .mockResolvedValueOnce({
        ...both,
        sessions: [
          other,
          here,
          { ...other, sessionId: "third", hostname: null },
        ],
      })
      .mockResolvedValueOnce(saved);
    const view = await accountAction("Signed-in devices");
    expect(invoke).toHaveBeenLastCalledWith("sync_account", {
      request: { action: "listSessions", email },
    });
    expect(view.findAll("dialog li button")).toHaveLength(1);
    const trigger = view.get("dialog li button");
    await trigger.trigger("click");
    expect(view.get('[id$="-review"]').text()).toContain("Laptop (sign-in 2)");
    await click(view, "Cancel");
    expect(document.activeElement).toBe(trigger.element);
    await click(view, "Refresh");
    expect(view.get("dialog li").text()).toContain("Laptop (sign-in 2)");
    expect(view.text()).toContain("Unnamed device");
    await click(view, "Close");
    expect(view.find("dialog").exists()).toBe(false);
    expect(invoke).toHaveBeenCalledTimes(4);
  });
  it.each([
    { problem: "no current session", sessions: [other] },
    {
      problem: "two current sessions",
      sessions: [here, { ...other, current: true }],
    },
    {
      problem: "duplicate IDs",
      sessions: [here, { ...other, sessionId: "here" }],
    },
  ])("withholds actions for a list with $problem", async ({ sessions }) => {
    native.mockResolvedValueOnce({ kind: "sessions", sessions });
    const view = await open();
    expect(alert(view)).toContain("Couldn’t load signed-in devices");
    expect(view.find("li").exists()).toBe(false);
  });
  it.each([
    ["sessionEnded", "selected sign-in has ended"],
    ["sessionChanged", "no longer available"],
  ])("refreshes the selected session after %s", async (kind, message) => {
    native
      .mockResolvedValueOnce(both)
      .mockResolvedValueOnce({ kind })
      .mockResolvedValueOnce(remaining);
    const view = await signOut();
    expect(invoke).toHaveBeenNthCalledWith(2, "sync_account", {
      request: {
        action: "signOutSession",
        email,
        callerSessionId: "here",
        sessionId: "away",
      },
    });
    expect(view.get('[role="status"]').text()).toContain(message);
    expect(view.get("li").text()).toContain("Laptop (sign-in 1)");
    expect(view.find("li button").exists()).toBe(false);
  });
  it.each([
    ["rejected", "permission"],
    ["conflict", "sign-in changed"],
    ["busy", "in progress"],
    ["sessionExpired", "sign-in has expired"],
  ])("handles %s without claiming revocation", async (reason, message) => {
    native.mockResolvedValueOnce(both).mockRejectedValueOnce({ reason });
    const view = await signOut();
    expect(alert(view)).toContain(message);
    await click(view, "Dismiss");
    expect(view.find("li button").exists()).toBe(reason === "busy");
    expect(!!view.emitted("close")).toBe(reason === "sessionExpired");
    expect(invoke).toHaveBeenCalledTimes(2);
  });
  it("rechecks an uncertain sign-out by session ID after a failed refresh", async () => {
    native
      .mockResolvedValueOnce(both)
      .mockRejectedValueOnce(new Error())
      .mockRejectedValueOnce(new Error())
      .mockResolvedValueOnce({
        ...both,
        sessions: [here, { ...other, sessionId: "replacement" }],
      });
    const view = await signOut();
    expect(alert(view)).toContain("Couldn’t confirm sign-out");
    await click(view, "Dismiss");
    await click(view, "Refresh");
    expect(view.get('[role="status"]').text()).toContain("no longer active");
    expect(view.get("li button").text()).toBe("Sign out");
  });
  it("warns when the target is still active after a lost reply", async () => {
    native
      .mockResolvedValueOnce(both)
      .mockRejectedValueOnce(new Error())
      .mockResolvedValueOnce(both);
    const view = await signOut();
    expect(alert(view)).toContain("still active");
    expect(view.find('[role="status"]').exists()).toBe(false);
  });
});
