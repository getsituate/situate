import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { initialFormats, setPreferences } from "@situate/localization";
import SyncRecoveryKeySettings from "./SyncRecoveryKeySettings.vue";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const native = vi.mocked(invoke);
const scope = "garden";
const email = "gardener@example.test";
const account = { kind: "savedAccounts", emails: [email] };
const ready = { kind: "ready" };
const pending = { kind: "pending", operationId: [7, 42, 15] };
const preview = { kind: "key", key: "sample-001-ABC", expiresInSeconds: 30 };
const command = "workspace_sync_replacement";

enableAutoUnmount(afterEach);
beforeEach(() => {
  native.mockReset().mockResolvedValue({ kind: "cancelled" });
  vi.stubGlobal("__SITUATE_LOCALIZATION_KEYS__", false);
  setPreferences({ language: "en", formats: initialFormats("en") });
  vi.spyOn(HTMLDialogElement.prototype, "showModal").mockImplementation(
    function (this: HTMLDialogElement) {
      this.open = true;
    },
  );
  vi.spyOn(HTMLDialogElement.prototype, "close").mockImplementation(function (
    this: HTMLDialogElement,
  ) {
    this.open = false;
  });
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

async function view() {
  const wrapper = mount(SyncRecoveryKeySettings, {
    attachTo: document.body,
    props: { scope, allowRestart: false },
  });
  await flushPromises();
  return wrapper;
}

async function prepare(result: unknown = preview) {
  native
    .mockResolvedValueOnce(ready)
    .mockResolvedValueOnce(account)
    .mockResolvedValueOnce(result);
  const wrapper = await view();
  await wrapper.get("section button").trigger("click");
  await flushPromises();
  expect(native).toHaveBeenLastCalledWith(command, {
    scope,
    request: { action: "prepare", email, attemptId: expect.any(String) },
  });
  const { attemptId } = (
    native.mock.calls.at(-1)![1] as { request: { attemptId: string } }
  ).request;
  return { wrapper, attemptId };
}

async function confirm(wrapper: Awaited<ReturnType<typeof view>>) {
  await wrapper.get('input[type="checkbox"]').setValue(true);
  await wrapper.get('button[type="submit"]').trigger("click");
  await flushPromises();
}

it("hides the saved key immediately but waits for the matching replacement to commit", async () => {
  const { wrapper, attemptId } = await prepare();
  const key = wrapper.get(
    'dialog[open] [role="textbox"][aria-readonly="true"]',
  );
  expect(key.text()).toBe(preview.key);
  expect(key.attributes("dir")).toBe("ltr");
  expect(key.attributes("tabindex")).toBe("0");
  expect(
    wrapper.get('button[type="submit"]').attributes("disabled"),
  ).toBeDefined();
  let commit!: () => void;
  native.mockReturnValueOnce(
    new Promise((resolve) => {
      commit = () => resolve({ kind: "committed" });
    }),
  );
  await confirm(wrapper);
  expect(native).toHaveBeenLastCalledWith(command, {
    scope,
    request: { action: "confirmSaved", attemptId },
  });
  expect(wrapper.text()).not.toContain(preview.key);
  expect(wrapper.get('[role="status"]').text()).toContain(
    "Checking synchronization",
  );
  expect(wrapper.get("section button").attributes("disabled")).toBeDefined();
  commit();
  await flushPromises();
  expect(wrapper.get('[role="status"]').text()).toBe(
    "The new recovery key is ready to use.",
  );
});

it("discards a cancelled preview and requires a fresh acknowledgement for the next key", async () => {
  const { wrapper, attemptId } = await prepare();
  await wrapper.get('input[type="checkbox"]').setValue(true);
  await wrapper.get('dialog[open] button[type="button"]').trigger("click");
  expect(native).toHaveBeenLastCalledWith(command, {
    scope,
    request: { action: "cancel", attemptId },
  });
  expect(wrapper.text()).not.toContain(preview.key);
  native
    .mockResolvedValueOnce(account)
    .mockResolvedValueOnce({ ...preview, key: "second-key" });
  await wrapper.get("section button").trigger("click");
  await flushPromises();
  expect(wrapper.get("code").text()).toBe("second-key");
  expect(
    wrapper.get('button[type="submit"]').attributes("disabled"),
  ).toBeDefined();
});

it("expires the preview at the native deadline and returns focus after dismissal", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  const { wrapper, attemptId } = await prepare();
  await vi.advanceTimersByTimeAsync(29999);
  expect(wrapper.get("code").text()).toBe(preview.key);
  await vi.advanceTimersByTimeAsync(1);
  expect(wrapper.text()).not.toContain(preview.key);
  expect(native).toHaveBeenLastCalledWith(command, {
    scope,
    request: { action: "cancel", attemptId },
  });
  expect(wrapper.get('[role="alert"]').text()).toContain(
    "Start again to get a new key",
  );
  await wrapper.get("dialog[open] button").trigger("click");
  expect(document.activeElement).toBe(wrapper.get("section button").element);
});

it("keeps replacement unavailable until a busy status read confirms it is ready", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  native.mockRejectedValueOnce("busy").mockResolvedValueOnce(ready);
  const wrapper = await view();
  expect(wrapper.find("section").exists()).toBe(false);
  await vi.advanceTimersToNextTimerAsync();
  expect(wrapper.get("section button").text()).toBe("Replace recovery key");
  expect(native).toHaveBeenLastCalledWith(command, {
    scope,
    request: { action: "status" },
  });
});

it("offers only recovery actions if another replacement became pending during sign-in", async () => {
  native
    .mockResolvedValueOnce(ready)
    .mockResolvedValueOnce(account)
    .mockResolvedValueOnce(pending);
  const wrapper = await view();
  await wrapper.get("section button").trigger("click");
  await flushPromises();
  expect(wrapper.find("code").exists()).toBe(false);
  expect(
    wrapper.findAll("section button").map((button) => button.text()),
  ).toEqual(["Check which key works", "Retry replacing the key"]);
  native
    .mockResolvedValueOnce(account)
    .mockRejectedValueOnce(new Error())
    .mockRejectedValueOnce(new Error());
  await wrapper.get("section button").trigger("click");
  await flushPromises();
  expect(wrapper.get('[role="alert"]').text()).toContain("Keep any copies");
  expect(wrapper.get("section button").text()).toBe("Check which key works");
});

it("cancels a key returned after leaving settings", async () => {
  let finish!: () => void;
  const { wrapper, attemptId } = await prepare(
    new Promise((resolve) => {
      finish = () => resolve(preview);
    }),
  );
  wrapper.unmount();
  native.mockClear();
  finish();
  await flushPromises();
  expect(native).toHaveBeenCalledWith(command, {
    scope,
    request: { action: "cancel", attemptId },
  });
});

it.each(["unconfirmed", "offline"])(
  "advises keeping both keys after an %s confirmation and checks the pending operation",
  async (outcome) => {
    const { wrapper } = await prepare();
    if (outcome === "offline") native.mockRejectedValueOnce(new Error());
    else native.mockResolvedValueOnce({ kind: outcome });
    native.mockResolvedValueOnce(pending);
    await confirm(wrapper);
    expect(wrapper.text()).not.toContain(preview.key);
    expect(wrapper.get('[role="alert"]').text()).toContain(
      "Keep any copies of the old and new recovery keys",
    );
    await wrapper.get("dialog[open] button").trigger("click");
    expect(wrapper.get("section button").text()).toBe("Check which key works");
    native
      .mockResolvedValueOnce(account)
      .mockResolvedValueOnce({ kind: "committed" });
    await wrapper.get("section button").trigger("click");
    await flushPromises();
    expect(native).toHaveBeenLastCalledWith(command, {
      scope,
      request: { action: "check", email, operationId: pending.operationId },
    });
    expect(wrapper.get('[role="status"]').text()).toContain("ready to use");
  },
);

it("retries the original operation instead of issuing another key and reports a stale rejection", async () => {
  native
    .mockResolvedValueOnce(pending)
    .mockResolvedValueOnce(account)
    .mockResolvedValueOnce({ kind: "rejectedStale" });
  const wrapper = await view();
  const retry = wrapper
    .findAll("section button")
    .find((b) => b.text() === "Retry replacing the key")!;
  await retry.trigger("click");
  await flushPromises();
  expect(native).toHaveBeenLastCalledWith(command, {
    scope,
    request: {
      action: "retryOriginal",
      email,
      operationId: pending.operationId,
    },
  });
  expect(wrapper.get('[role="alert"]').text()).toContain("didn’t take effect");
  expect(wrapper.get("section button").text()).toBe("Replace recovery key");
  expect(wrapper.text()).not.toContain("ready to use");
});

it.each([
  ["busy", "Synchronization is busy"],
  ["sessionExpired", "Sign in again"],
  ["offline", "Couldn’t prepare a new recovery key"],
])("does not repeat preparation after %s", async (cause, message) => {
  native
    .mockResolvedValueOnce(ready)
    .mockResolvedValueOnce(account)
    .mockRejectedValueOnce(cause)
    .mockResolvedValueOnce({ kind: "cancelled" })
    .mockResolvedValueOnce(ready);
  const wrapper = await view();
  await wrapper.get("section button").trigger("click");
  await flushPromises();
  expect(wrapper.get('[role="alert"]').text()).toContain(message);
  expect(
    native.mock.calls.filter(
      ([, args]) =>
        (args as { request: { action: string } }).request.action === "prepare",
    ),
  ).toHaveLength(1);
  expect(native).toHaveBeenLastCalledWith(command, {
    scope,
    request: { action: "status" },
  });
  expect(wrapper.find("code").exists()).toBe(false);
});
