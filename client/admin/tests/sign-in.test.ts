import { flushPromises, mount } from "@vue/test-utils";
import { expect, it } from "vitest";
import App from "../src/App.vue";
import SignIn from "../src/SignIn.vue";
import { failure, pendingResponse, respond, stubDialog } from "./portal";

it("keeps validation by the field and clears a rejected code before changing address", async () => {
  const send = respond(
    failure(400),
    Response.json({ challengeId: "first" }),
    failure(401),
    Response.json({ challengeId: "second" }),
    Response.json({ expiresIn: 60 }),
  );
  const login = mount(SignIn, { props: { expired: false } });
  const form = login.get("form");
  async function submit(value: string) {
    await form.get("input").setValue(value);
    await form.trigger("submit");
    await flushPromises();
  }
  await submit("invalid");
  expect(form.get("[role=alert]").text()).toContain("Check your entry");
  expect(form.get("input").attributes("aria-invalid")).toBe("true");
  await submit("first@example.invalid");
  await submit("000001");
  expect(form.get("[role=alert]").text()).toContain("incorrect or has expired");
  expect(form.get("input").element.value).toBe("");
  await login.get(".actions button:last-child").trigger("click");
  expect(form.find("[role=alert]").exists()).toBe(false);
  await submit("second@example.invalid");
  await submit("000002");
  expect(JSON.parse(String(send.mock.calls[4][1]?.body))).toEqual({
    challengeId: "second",
    code: "000002",
  });
  expect(login.emitted("authenticated")).toHaveLength(1);
});

it("prevents duplicate requests and allows retry after throttling without a delay header", async () => {
  const pending = pendingResponse();
  const send = respond(
    pending.promise,
    Response.json({ challengeId: "retry" }),
  );
  const login = mount(SignIn, { props: { expired: false } });
  const dialog = stubDialog(login);
  await login.get("input").setValue("admin@example.invalid");
  await login.get("form").trigger("submit");
  await login.get("form").trigger("submit");
  expect(send).toHaveBeenCalledTimes(1);
  expect(login.get("input").element.disabled).toBe(true);
  pending.resolve(failure(429));
  await flushPromises();
  expect(dialog.open).toBe(true);
  expect(login.get("dialog [role=alert]").text()).toBe(
    "Too many attempts. Try again later.",
  );
  await login.get("dialog button").trigger("click");
  expect(dialog.open).toBe(false);
  await login.get("form").trigger("submit");
  await flushPromises();
  expect(login.get("h1").text()).toBe("Check your email");
});

it("opens the directory only after verification and signs out without an expiry warning", async () => {
  const pending = pendingResponse();
  respond(
    failure(401),
    Response.json({ challengeId: "test" }),
    pending.promise,
    Response.json({ items: [], next: null }),
    new Response(null, { status: 204 }),
  );
  const app = mount(App, { attachTo: document.body });
  await flushPromises();
  await app.get("input").setValue("admin@example.invalid");
  await app.get("form button").trigger("click");
  await flushPromises();
  await app.get("input").setValue("123456");
  await app.get("form button").trigger("click");
  expect(app.get("form button").text()).toBe("Checking code…");
  expect(app.find("nav").exists()).toBe(false);
  pending.resolve(Response.json({ expiresIn: 60 }));
  await flushPromises();
  expect(app.get("h1").text()).toBe("Bug reports");
  await app.get("header button").trigger("click");
  await flushPromises();
  expect(app.get("input").element.value).toBe("");
  expect(app.text()).not.toContain("session has ended");
});
