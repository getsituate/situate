import { flushPromises, mount } from "@vue/test-utils";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import ReportTokens from "../src/ReportTokens.vue";
import App from "../src/App.vue";
import { failure, pendingResponse, respond } from "./portal";

const token = { id: "key-1", createdAt: 1000, expiresAt: 2000 };
const secret = `sreport_${"a".repeat(64)}`;
const created = { id: token.id, secret };
const list = () => Response.json({ tokens: [token] });

beforeEach(() => {
  Object.assign(HTMLDialogElement.prototype, {
    showModal(this: HTMLDialogElement) {
      this.open = true;
    },
    close(this: HTMLDialogElement) {
      this.open = false;
      this.dispatchEvent(new Event("close"));
    },
  });
});
afterEach(() => {
  Reflect.deleteProperty(HTMLDialogElement.prototype, "showModal");
  Reflect.deleteProperty(HTMLDialogElement.prototype, "close");
});

it("creates once, copies on request and never redisplays the secret on reopen", async () => {
  const pending = pendingResponse();
  const send = respond(Response.json({ tokens: [] }), pending.promise, list());
  const writeText = vi
    .fn()
    .mockRejectedValueOnce(new Error())
    .mockResolvedValueOnce(undefined);
  vi.stubGlobal("navigator", { clipboard: { writeText } });
  const view = mount(ReportTokens);
  await flushPromises();
  const button = view.get(".primary");
  await button.trigger("click");
  await button.trigger("click");
  expect(send).toHaveBeenCalledTimes(2);
  expect(send).toHaveBeenLastCalledWith(
    "/api/session",
    expect.objectContaining({
      body: JSON.stringify({ action: "createToken" }),
    }),
  );
  pending.resolve(
    Response.json({ tokens: [{ ...token, id: "another" }, token], created }),
  );
  await flushPromises();
  expect(view.text()).toContain("Token ID: key-1");
  expect(view.get("code.description").text()).toBe(secret);
  expect(writeText).not.toHaveBeenCalled();
  await view.get(".primary").trigger("click");
  await flushPromises();
  expect(view.get("[role=alert]").text()).toContain("manually");
  await view.get(".primary").trigger("click");
  await flushPromises();
  expect(writeText).toHaveBeenCalledWith(secret);
  expect(view.text()).toContain("Copied");
  view.unmount();
  const reopened = mount(ReportTokens);
  await flushPromises();
  expect(reopened.text()).toContain(token.id);
  expect(reopened.text()).not.toContain(secret);
});

it("requires confirmation and reloads the list after an uncertain revocation", async () => {
  const send = respond(list(), failure(503), Response.json({ tokens: [] }));
  const view = mount(ReportTokens);
  await flushPromises();
  await view.get("li button").trigger("click");
  await view.get("li .actions button").trigger("click");
  expect(send).toHaveBeenCalledTimes(1);
  await view.get("li button").trigger("click");
  await view.get("li .primary").trigger("click");
  await flushPromises();
  expect(view.get("[role=alert]").text()).toContain("confirm");
  await view.get(".content button").trigger("click");
  await flushPromises();
  expect(view.text()).toContain("No active tokens");
  expect(
    send.mock.calls.map(([, options]) => JSON.parse(String(options?.body))),
  ).toEqual([
    { action: "listTokens" },
    { action: "revokeToken", id: token.id },
    { action: "listTokens" },
  ]);
});

it("unlocks the dialog and offers to check the list when creation times out", async () => {
  const controller = new AbortController();
  const timeout = vi
    .spyOn(AbortSignal, "timeout")
    .mockReturnValue(controller.signal);
  try {
    const send = respond(list());
    send.mockImplementationOnce(
      (_, options) =>
        new Promise((_, reject) => {
          options?.signal?.addEventListener("abort", () =>
            reject(controller.signal.reason),
          );
        }),
    );
    const view = mount(ReportTokens);
    await flushPromises();
    timeout.mockClear();
    await view.get(".primary").trigger("click");
    expect(timeout).toHaveBeenCalledWith(15000);
    expect(view.get(".bar button").attributes("disabled")).toBeDefined();
    controller.abort(new DOMException("Timed out", "TimeoutError"));
    await flushPromises();
    expect(view.get(".bar button").attributes("disabled")).toBeUndefined();
    expect(view.get("[role=alert]").text()).toContain(
      "Couldn’t confirm the change",
    );
    expect(view.get(".content button").text()).toBe("Check token list");
    expect(send).toHaveBeenCalledTimes(2);
  } finally {
    timeout.mockRestore();
  }
});

it("ignores a token that arrives after the session ends", async () => {
  vi.useFakeTimers();
  const pending = pendingResponse();
  respond(
    Response.json({ expiresIn: 60 }),
    Response.json({ items: [], next: null }),
    list(),
    pending.promise,
  );
  const app = mount(App);
  await flushPromises();
  await app.get('.bar button[aria-haspopup="dialog"]').trigger("click");
  await flushPromises();
  await app.get("dialog[open] .primary").trigger("click");
  await vi.advanceTimersByTimeAsync(60000);
  pending.resolve(Response.json({ tokens: [token], created }));
  await flushPromises();
  expect(app.text()).toContain("session has ended");
  expect(app.text()).not.toContain(secret);
  expect(app.find("#tokens-title").exists()).toBe(false);
});
