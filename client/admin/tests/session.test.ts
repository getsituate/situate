import { flushPromises, mount } from "@vue/test-utils";
import { expect, it, vi } from "vitest";
import App from "../src/App.vue";
import { failure, pendingResponse, respond } from "./portal";

const session = () => Response.json({ expiresIn: 60 });
const reports = () => Response.json({ items: [], next: null });

it("distinguishes an unavailable portal from an uncertain session and retries both", async () => {
  respond(failure(404), failure(503), session(), reports());
  const app = mount(App);
  await flushPromises();
  expect(app.get("[role=alert]").text()).toContain("Could not complete");
  expect(app.get("button").text()).toBe("Try again");
  await app.get("button").trigger("click");
  await flushPromises();
  expect(app.get("[role=alert]").text()).toContain("may still be signed in");
  expect(app.find("nav").exists()).toBe(false);
  expect(app.text()).toContain("Sign out");
  await app.get(".primary").trigger("click");
  await flushPromises();
  expect(app.get("h1").text()).toBe("Bug reports");
});

it("hides protected views until a failed logout is confirmed or the session is gone", async () => {
  respond(session(), reports(), failure(503), failure(401));
  const app = mount(App);
  await flushPromises();
  await app.get("header button").trigger("click");
  expect(app.find("nav").exists()).toBe(false);
  await flushPromises();
  expect(app.get("[role=alert]").text()).toContain(
    "Could not confirm sign-out",
  );
  await app.get("button").trigger("click");
  await flushPromises();
  expect(app.get("h1").text()).toBe("Sign in");
  expect(app.text()).not.toContain("session has ended");
});

it("ignores a session response that arrives after another tab signs out", async () => {
  const channel = new EventTarget();
  vi.stubGlobal(
    "BroadcastChannel",
    class {
      addEventListener = channel.addEventListener.bind(channel);
      close = vi.fn();
    },
  );
  const pending = pendingResponse();
  const send = respond(pending.promise);
  const app = mount(App);
  channel.dispatchEvent(new MessageEvent("message"));
  pending.resolve(session());
  await flushPromises();
  expect(app.get("[role=status]").text()).toContain("session has ended");
  expect(send).toHaveBeenCalledTimes(1);
});

it("never opens the directory if checking took the entire session lifetime", async () => {
  vi.useFakeTimers();
  const pending = pendingResponse();
  const send = respond(pending.promise);
  const app = mount(App);
  vi.advanceTimersByTime(60000);
  pending.resolve(session());
  await flushPromises();
  expect(app.get("[role=status]").text()).toContain("session has ended");
  expect(send).toHaveBeenCalledTimes(1);
});

it.each(["timer", "visibilitychange"])(
  "clears the directory on expiry via %s",
  async (source) => {
    vi.useFakeTimers();
    respond(session(), reports());
    const app = mount(App);
    await flushPromises();
    expect(app.get("h1").text()).toBe("Bug reports");
    if (source === "timer") await vi.advanceTimersByTimeAsync(60000);
    else {
      vi.setSystemTime(Date.now() + 60000);
      document.dispatchEvent(new Event("visibilitychange"));
      await flushPromises();
    }
    expect(app.find("nav").exists()).toBe(false);
    expect(app.get("[role=status]").text()).toContain("session has ended");
  },
);

it("clears the page before history restoration and checks access again", async () => {
  const send = respond(session(), reports(), failure(401));
  const root = document.createElement("div");
  root.id = "app";
  document.body.append(root);
  try {
    await import("../src/main");
    await flushPromises();
    window.dispatchEvent(new PageTransitionEvent("pageshow"));
    await flushPromises();
    expect(send).toHaveBeenCalledTimes(2);
    expect(root.textContent).toContain("Bug reports");
    window.dispatchEvent(new PageTransitionEvent("pagehide"));
    expect(root.textContent).toBe("");
    window.dispatchEvent(
      new PageTransitionEvent("pageshow", { persisted: true }),
    );
    expect(root.textContent).toContain("Loading");
    await flushPromises();
    expect(root.textContent).toContain("Sign in");
    expect(root.querySelector("nav")).toBeNull();
  } finally {
    window.dispatchEvent(new PageTransitionEvent("pagehide"));
    root.remove();
  }
});
