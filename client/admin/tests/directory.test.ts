import { flushPromises, mount } from "@vue/test-utils";
import { expect, it } from "vitest";
import App from "../src/App.vue";
import Directory from "../src/SupportDirectory.vue";
import { failure, pendingResponse, respond, stubDialog } from "./portal";

const report = {
  id: "r1",
  platform: "Windows",
  appVersion: "1",
  receivedAt: 0,
};
const reports = () => Response.json({ items: [report], next: "cursor" });
const empty = () => Response.json({ items: [], next: null });

it("retries the same page after denial and returns to the previous results", async () => {
  const send = respond(reports(), failure(403), empty(), reports());
  const view = mount(Directory);
  await flushPromises();
  expect(view.get("li").text()).toContain("Windows");
  await view.get(".pager button:last-child").trigger("click");
  await flushPromises();
  expect(view.get("[role=alert]").text()).toContain("don’t have access");
  await view.get(".directory button").trigger("click");
  await flushPromises();
  expect(view.get(".directory").text()).toBe("No more results.");
  await view.get(".pager button").trigger("click");
  await flushPromises();
  expect(view.get("li").text()).toContain("Windows");
  expect(send.mock.calls.map(([, options]) => options?.body)).toEqual([
    '{"after":null}',
    '{"after":"cursor"}',
    '{"after":"cursor"}',
    '{"after":null}',
  ]);
});

it("discards a late report list and resets the account query when switching areas", async () => {
  const pending = pendingResponse();
  respond(pending.promise, empty(), empty(), empty());
  const view = mount(Directory);
  await flushPromises();
  await view.get("nav button:last-child").trigger("click");
  await flushPromises();
  await view.get("input").setValue("sample");
  pending.resolve(reports());
  await flushPromises();
  expect(view.get(".directory").text()).toBe("No accounts found.");
  await view.get("nav button").trigger("click");
  await flushPromises();
  expect(view.get(".directory").text()).toContain("No reports");
  await view.get("nav button:last-child").trigger("click");
  await flushPromises();
  expect(view.get("input").element.value).toBe("");
});

it("does not replace a reopened report with a late response from a dismissed dialog", async () => {
  const pending = pendingResponse();
  const details = {
    ...report,
    architecture: "x64",
    platformVersion: "11",
    events: [],
    incidents: [],
  };
  respond(
    reports(),
    pending.promise,
    Response.json({ ...report, details, description: "Updated" }),
  );
  const view = mount(Directory);
  const dialog = stubDialog(view);
  await flushPromises();
  await view.get("li button").trigger("click");
  expect(dialog.open).toBe(true);
  await view.get("dialog").trigger("cancel");
  expect(dialog.open).toBe(false);
  await view.get("li button").trigger("click");
  await flushPromises();
  pending.resolve(Response.json({ ...report, details, description: "Old" }));
  await flushPromises();
  expect(view.get(".description").text()).toBe("Updated");
});

it("shows the selected account, then clears its details for an unmatched search", async () => {
  const summary = { id: "a1", maskedEmail: "a***@example.invalid" };
  const email = "admin@example.invalid";
  const send = respond(
    empty(),
    Response.json({ items: [summary], next: null }),
    Response.json({
      id: summary.id,
      email,
      sessions: 1,
      devices: 1,
      activeCopies: 0,
      usedBytes: 0,
      stagedBytes: 0,
      limitBytes: 0,
    }),
    failure(404),
    Response.json({ expiresIn: 30 }),
  );
  const view = mount(Directory, { attachTo: document.body });
  stubDialog(view);
  await flushPromises();
  await view.get("nav button:last-child").trigger("click");
  await flushPromises();
  expect(view.get("li").text()).toContain(summary.maskedEmail);
  await view.get("li button").trigger("click");
  await flushPromises();
  expect(view.get("dialog").text()).toContain(email);
  expect(view.find("meter").exists()).toBe(false);
  await view.get("dialog button").trigger("click");
  await view.get("input").setValue(" missing ");
  await view.get("form button").trigger("click");
  await flushPromises();
  expect(send.mock.calls[3][1]?.body).toBe('{"query":"missing"}');
  expect(view.get("dialog").text()).not.toContain(email);
  expect(view.get("[role=alert]").text()).toBe("No matching account.");
});

it("ends access when a refresh finds the portal disabled", async () => {
  respond(Response.json({ expiresIn: 60 }), reports(), failure(404));
  const view = mount(App);
  await flushPromises();
  expect(view.get("li").text()).toContain("Windows");
  await view.get('button[aria-label="Refresh"]').trigger("click");
  await flushPromises();
  expect(view.get("[role=status]").text()).toContain("session has ended");
  expect(view.find("li").exists()).toBe(false);
});

it.each([
  [401, "expired"],
  [404, "expired"],
  [503, "unverified"],
] as const)(
  "withholds a missing report message after a %i session check",
  async (status, event) => {
    const send = respond(reports(), failure(404), failure(status));
    const view = mount(Directory);
    stubDialog(view);
    await flushPromises();
    await view.get("li button").trigger("click");
    await flushPromises();
    expect(send.mock.calls.at(-1)?.[0]).toBe("/api/session");
    expect(view.emitted(event)).toHaveLength(1);
    expect(view.text()).not.toContain("no longer available");
  },
);
