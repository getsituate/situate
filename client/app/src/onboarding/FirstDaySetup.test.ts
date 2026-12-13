import { initialFormats, setPreferences } from "@situate/localization";
import { enableAutoUnmount, mount } from "@vue/test-utils";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import FirstDaySetup from "./FirstDaySetup.vue";

enableAutoUnmount(afterEach);
beforeEach(() => vi.stubGlobal("__SITUATE_LOCALIZATION_KEYS__", false));
afterEach(() => {
  vi.unstubAllGlobals();
  setPreferences({ language: "en", formats: initialFormats("en") });
});

test("the email example defaults to the draft and keeps the selected message when returning from plugins", async () => {
  const view = mount(FirstDaySetup, {
    props: { stage: "overview", context: "" },
    attachTo: document.body,
  });
  const heading = () => view.get("h1");
  const message = () => view.get(".example-thread");
  const request = () => view.get("button[aria-pressed]:first-child");
  expect(document.activeElement).toBe(heading().element);
  expect(message().text()).toContain("Thursday at 10:00");
  expect(message().findAll("li")).toHaveLength(2);
  expect(view.get('button[aria-pressed="true"]').text()).toBe("Draft");
  expect(request().text()).toBe("Request");
  expect(request().attributes("aria-controls")).toBe(
    message().attributes("id"),
  );

  await request().trigger("click");
  expect(request().attributes("aria-pressed")).toBe("true");
  expect(message().text()).toMatch(/^Draft a reply to Lea\./);
  expect(message().findAll("li")).toHaveLength(0);
  await view.get("button:not([aria-pressed])").trigger("click");
  expect(view.emitted("next")).toHaveLength(1);

  await view.setProps({ stage: "plugins" });
  expect(document.activeElement).toBe(heading().element);
  expect(heading().text()).toBe("Build tools for the way you work.");
  expect(message().text()).toContain("Read-only access is enough.");
  expect(view.find("button[aria-pressed]").exists()).toBe(false);
  const [back, next] = view.findAll("button");
  await back?.trigger("click");
  expect(view.emitted("back")).toHaveLength(1);
  await next?.trigger("click");
  expect(view.emitted("next")).toHaveLength(2);

  await view.setProps({ stage: "overview" });
  expect(request().attributes("aria-pressed")).toBe("true");
});

test("About you opens with blank context and delegates multiline edits without clearing the parent's value on navigation", async () => {
  const view = mount(FirstDaySetup, {
    props: { stage: "about", context: "" },
    attachTo: document.body,
  });
  const field = () => view.get("textarea");
  expect(document.activeElement).toBe(view.get("h1").element);
  expect(view.get("label").attributes("for")).toBe(field().attributes("id"));
  const help = document.getElementById(field().attributes("aria-describedby")!);
  expect(help?.textContent).toContain("future AI chats");
  expect(view.findAll("button").map((button) => button.text())).toEqual([
    "Back",
    "Open workspace",
  ]);
  const submit = () => view.get<HTMLButtonElement>('button[type="submit"]');
  expect(submit().element.disabled).toBe(false);
  await view.get("form").trigger("submit");
  expect(view.emitted("open")).toHaveLength(1);

  const context = "I run workshops.\nI keep my notes here.";
  await field().setValue(context);
  expect(view.emitted("update:context")).toEqual([[context]]);
  await view.setProps({ context });
  await view.get('button[type="button"]').trigger("click");
  expect(view.emitted("back")).toHaveLength(1);
  await view.setProps({ stage: "plugins" });
  await view.setProps({ stage: "about", busy: true });
  expect(field().element.value).toBe(context);
  expect(field().element.readOnly).toBe(true);
  expect(submit().element.disabled).toBe(true);
  await view.get("form").trigger("submit");
  expect(view.emitted("open")).toHaveLength(1);
});

test("the unfinished workspace panel offers only a fresh workspace and a return to the list", async () => {
  setPreferences({ language: "de", formats: initialFormats("de") });
  const view = mount(FirstDaySetup, {
    props: { stage: "legacy", context: "" },
  });
  expect(view.get("p").text()).toContain(
    "Der bisherige Ordner bleibt unverändert.",
  );
  expect(view.findAll("button").map((button) => button.text())).toEqual([
    "Zurück zur Arbeitsbereichsliste",
    "Neuen Arbeitsbereich erstellen",
  ]);
  await view.get("button:first-child").trigger("click");
  await view.get("button:last-child").trigger("click");
  expect(view.emitted("workspaces")).toHaveLength(1);
  expect(view.emitted("create")).toHaveLength(1);
  expect(view.emitted("open")).toBeUndefined();
});
