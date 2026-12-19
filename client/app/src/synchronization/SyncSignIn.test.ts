import { invoke } from "@tauri-apps/api/core";
import {
  enableAutoUnmount,
  flushPromises,
  mount,
  type VueWrapper,
} from "@vue/test-utils";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import SyncSignIn from "./SyncSignIn.vue";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const native = vi.mocked(invoke);
const email = "reader@example.test";
const challengeId = "challenge";
const sent = { kind: "codeSent", challengeId };
const session = { kind: "session", hasSavedSession: false };
const saved = { kind: "savedAccounts", emails: [email] };

enableAutoUnmount(afterEach);
beforeEach(() => {
  native.mockReset().mockResolvedValue({ kind: "cancelled" });
  vi.stubGlobal("__SITUATE_LOCALIZATION_KEYS__", false);
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

async function open(props: InstanceType<typeof SyncSignIn>["$props"] = {}) {
  const view = mount(SyncSignIn, { props, attachTo: document.body });
  await flushPromises();
  return view;
}
async function submit(view: VueWrapper, value?: string) {
  if (value) await view.get("input").setValue(value);
  await view.get("form").trigger("submit");
  await flushPromises();
}
async function click(view: VueWrapper, label: string) {
  await view
    .findAll("button")
    .find((button) => button.text() === label)!
    .trigger("click");
  await flushPromises();
}
async function requestCode() {
  native.mockResolvedValueOnce(session).mockResolvedValueOnce(sent);
  const view = await open();
  await submit(view, ` ${email} `);
  return view;
}

it("retries failed discovery and continues with the only saved account for this workspace", async () => {
  native
    .mockResolvedValueOnce({ kind: "session" })
    .mockResolvedValueOnce(saved);
  const view = await open({ setup: true, scope: "notes" });
  expect(view.get('[role="alert"]').text()).toContain(
    "check your saved sign-ins",
  );
  await click(view, "Dismiss");
  await click(view, "Check again");
  expect(invoke).toHaveBeenLastCalledWith("sync_account", {
    request: { action: "savedAccounts", scope: "notes" },
  });
  expect(view.emitted("continue")).toEqual([[email]]);
});

it("honors explicit account choice even for a single saved sign-in", async () => {
  native.mockResolvedValueOnce(saved);
  const view = await open({ setup: true, choose: true });
  expect(view.emitted("continue")).toBeUndefined();
  await click(view, email);
  expect(view.emitted("continue")).toEqual([[email]]);
});

it("closes a lookup without offering sign-in when no service is configured", async () => {
  native.mockRejectedValueOnce({ reason: "notConfigured" });
  const view = await open({ setup: true, lookupOnly: true });
  expect(view.emitted("close")).toHaveLength(1);
  expect(view.find("input").exists()).toBe(false);
});

it("checks a manually entered address for a saved session before sending mail", async () => {
  native
    .mockResolvedValueOnce({
      kind: "savedAccounts",
      emails: [email, "other@example.test"],
    })
    .mockResolvedValueOnce({ kind: "session", hasSavedSession: true });
  const view = await open({ setup: true });
  await click(view, "Add another account");
  await submit(view, ` ${email} `);
  expect(invoke).toHaveBeenLastCalledWith("sync_account", {
    request: { action: "session", email },
  });
  expect(view.emitted("continue")).toEqual([[email]]);
});

it("requires a fresh code for reauthentication and lets the user correct a rejected code", async () => {
  native
    .mockResolvedValueOnce(sent)
    .mockRejectedValueOnce({ reason: "rejected" })
    .mockResolvedValueOnce({ kind: "signedIn" });
  const view = await open({ reauthenticate: email });
  expect(view.find("input").exists()).toBe(false);
  await submit(view);
  expect(invoke).toHaveBeenNthCalledWith(1, "sync_account", {
    request: { action: "requestCode", email, attemptId: expect.any(String) },
  });
  await submit(view, "000001");
  expect(view.text()).toContain("code wasn’t accepted");
  expect(document.activeElement).toBe(view.get("input").element);
  await submit(view, "012345");
  expect(view.text()).not.toContain("code wasn’t accepted");
  expect(invoke).toHaveBeenLastCalledWith("sync_account", {
    request: { action: "verifyCode", email, code: "012345", challengeId },
  });
  expect(view.emitted("continue")).toEqual([[email]]);
});

it("requires explicit creation with the verified challenge and blocks cancellation while saving", async () => {
  const view = await requestCode();
  native.mockResolvedValueOnce({ kind: "creationRequired" });
  await submit(view, "123456");
  expect(view.text()).toContain(`no Situate account for ${email}`);
  expect(view.emitted("continue")).toBeUndefined();
  let finish!: () => void;
  native.mockReturnValueOnce(
    new Promise((resolve) => {
      finish = () => resolve({ kind: "signedIn" });
    }),
  );
  await submit(view);
  await view.get("dialog").trigger("cancel");
  expect(view.emitted("close")).toBeUndefined();
  expect(invoke).toHaveBeenLastCalledWith("sync_account", {
    request: { action: "confirmCreation", email, challengeId },
  });
  finish();
  await flushPromises();
  expect(view.emitted("continue")).toEqual([[email]]);
});

it("does not report success or reuse the challenge after an uncertain creation", async () => {
  const view = await requestCode();
  native
    .mockResolvedValueOnce({ kind: "creationRequired" })
    .mockRejectedValueOnce(new Error());
  await submit(view, "123456");
  await submit(view);
  expect(view.get('[role="alert"]').text()).toContain(
    "could not confirm account creation",
  );
  await click(view, "Dismiss");
  expect(view.get("input").element.value).toBe(email);
  expect(view.emitted("continue")).toBeUndefined();
});

it("cancels the original attempt on Back and ignores a late verification", async () => {
  const view = await requestCode();
  const args = native.mock.calls[1]![1] as { request: { attemptId: string } };
  let finish!: () => void;
  native.mockReturnValueOnce(
    new Promise((resolve) => {
      finish = () => resolve({ kind: "signedIn" });
    }),
  );
  await submit(view, "123456");
  await click(view, "Back");
  expect(invoke).toHaveBeenLastCalledWith("sync_account", {
    request: { action: "cancel", attemptId: args.request.attemptId },
  });
  finish();
  await flushPromises();
  expect(view.get("input").element.value).toBe(email);
  expect(view.emitted("continue")).toBeUndefined();
});

it("waits for dismissal before closing when cancellation is unconfirmed", async () => {
  const view = await requestCode();
  native.mockRejectedValueOnce(new Error());
  await view.get("dialog").trigger("cancel");
  await flushPromises();
  expect(view.get('[role="alert"]').text()).toContain(
    "could not confirm cancellation",
  );
  expect(view.emitted("close")).toBeUndefined();
  await click(view, "Dismiss");
  expect(view.emitted("close")).toHaveLength(1);
});

it.each([
  ["expired", "no longer active", "email"],
  ["offline", "could not confirm verification", "numeric"],
])(
  "recovers from %s verification without continuing",
  async (reason, message, mode) => {
    const view = await requestCode();
    native.mockRejectedValueOnce({ reason });
    await submit(view, "123456");
    expect(view.get('[role="alert"]').text()).toContain(message);
    await click(view, "Dismiss");
    expect(view.get("input").attributes("inputmode")).toBe(mode);
    expect(view.emitted("continue")).toBeUndefined();
  },
);

it.each([
  ["notConfigured", "unavailable on this device"],
  ["rejected", "isn’t allowed"],
  ["offline", "Could not confirm that the sign-in code was sent"],
])(
  "explains %s code delivery without prompting for a code",
  async (reason, message) => {
    native.mockResolvedValueOnce(session).mockRejectedValueOnce({ reason });
    const view = await open();
    await submit(view, email);
    expect(view.get('[role="alert"]').text()).toContain(message);
    expect(view.get("input").element.value).toBe(email);
  },
);

it("counts down the service retry interval and clears it before the next attempt", async () => {
  vi.useFakeTimers({ toFake: ["Date", "setInterval", "clearInterval"] });
  native
    .mockResolvedValueOnce(session)
    .mockRejectedValueOnce({ reason: "throttled", retryAfterSeconds: 61 });
  const view = await open();
  await submit(view, email);
  expect(view.get('[role="timer"]').text()).toContain("1 min 1 sec");
  await vi.advanceTimersByTimeAsync(2000);
  expect(view.get('[role="timer"]').text()).toContain("59 sec");
  await vi.advanceTimersByTimeAsync(59000);
  expect(view.get('[role="alert"]').text()).toContain(
    "request another code now",
  );
  await click(view, "Dismiss");
  native
    .mockResolvedValueOnce(session)
    .mockRejectedValueOnce({ reason: "throttled", retryAfterSeconds: 3601 });
  await submit(view, email);
  expect(view.get('[role="alert"]').text()).toContain("Wait a little");
});
