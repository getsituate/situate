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

test("each example starts with the request and shows a result without acting on the workspace", async () => {
  const view = mount(FirstDaySetup, {
    props: { stage: "overview", context: "" },
    attachTo: document.body,
  });
  const click = (name: string) =>
    view
      .findAll("button")
      .find((button) => button.text() === name)!
      .trigger("click");
  const thread = () => view.get(".example-thread");
  for (const [index, [request, result]] of [
    ["Six friends", "Pizza night on Saturday"],
    ["two tasks", "By Friday"],
    ["What’s left", "gluten-free pizza dough"],
    ["an hour", "calendar plugin with read access"],
    ["recipe collection", "Tomato and basil salad"],
  ].entries()) {
    if (index === 4) await view.setProps({ stage: "plugins" });
    expect(document.activeElement).toBe(view.get("h1").element);
    expect(view.get(".example-story").text()).toBe("Pizza night with friends");
    const dots = view.get(".example-progress");
    expect(dots.attributes("aria-hidden")).toBe("true");
    expect(dots.findAll("span")).toHaveLength(5);
    expect(dots.get(".current").element).toBe(dots.element.children[index]);
    const description = view.get("h1").attributes("aria-describedby");
    expect(document.getElementById(description!)?.textContent).toBe(
      `Example ${index + 1} of 5`,
    );
    const selected = view.get('button[aria-pressed="true"]');
    expect(selected.text()).toBe("Request");
    expect(selected.attributes("aria-controls")).toBe(
      thread().attributes("id"),
    );
    expect(thread().text()).toContain(request);
    await click("Result");
    expect(thread().text()).toContain(result);
    if (index === 2)
      expect(
        thread()
          .findAll("li")
          .map((row) => row.text()),
      ).toEqual([
        "Pizza night on Saturday",
        "Buy ingredients",
        "Pick up drinks",
      ]);
    if (index === 4) {
      await click("Vegan");
      await click("Gluten-free");
      expect(thread().findAll("li")).toHaveLength(1);
      expect(thread().text()).toContain("Tomato and basil salad");
    }
    await click("Skip");
    expect(view.emitted("skip")).toHaveLength(index + 1);
    await click("Continue");
  }
  expect(view.emitted("next")).toHaveLength(2);
  await click("Back");
  expect(view.emitted("back")).toHaveLength(1);
  await view.setProps({ stage: "overview" });
  expect(thread().text()).toContain("an hour");
  expect(
    view.find(".example-progress span:nth-child(4).current").exists(),
  ).toBe(true);
  await click("Back");
  expect(thread().text()).toContain("What’s left");
  expect(
    view.find(".example-progress span:nth-child(3).current").exists(),
  ).toBe(true);
  expect(view.emitted("open")).toBeUndefined();
});

test("About you opens with blank context and delegates multiline edits without clearing the parent's value on navigation", async () => {
  const view = mount(FirstDaySetup, {
    props: { stage: "about", context: "" },
    attachTo: document.body,
  });
  expect(view.find(".example-progress").exists()).toBe(false);
  const field = () => view.get("textarea");
  expect(document.activeElement).toBe(view.get("h1").element);
  expect(view.get("label").attributes("for")).toBe(field().attributes("id"));
  const help = document.getElementById(field().attributes("aria-describedby")!);
  expect(help?.textContent).toContain("future AI chats");
  expect(view.findAll("button").map((button) => button.text())).toEqual([
    "Back",
    "Finish setup",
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
