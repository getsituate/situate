import { mount } from "@vue/test-utils";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { nextTick } from "vue";
import GuideOverlay, { type GuideStep } from "./GuideOverlay.vue";

const step: GuideStep = {
  id: "open",
  title: "Open Settings",
  text: "Find your working rules.",
  anchors: [{ selector: "#settings" }],
};
let scope: HTMLElement;
let button: HTMLButtonElement;
let unmount: () => void;

beforeEach(() => {
  vi.useFakeTimers();
  scope = document.createElement("main");
  button = document.createElement("button");
  button.id = "settings";
  scope.append(button);
  document.body.append(scope);
  const box = new DOMRect(30, 50, 90, 40);
  vi.spyOn(button, "getClientRects").mockReturnValue(
    Object.assign([box], { item: () => box }),
  );
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(
    function (this: HTMLElement) {
      return this === button ? box : new DOMRect(0, 0, 900, 600);
    },
  );
});
afterEach(() => {
  unmount();
  scope.remove();
  vi.useRealTimers();
  vi.restoreAllMocks();
});
async function show(current = step) {
  const wrapper = mount(GuideOverlay, {
    attachTo: document.body,
    props: { scope, step: current, closeLabel: "Dismiss" },
  });
  unmount = () => wrapper.unmount();
  await nextTick();
  await frame();
  return wrapper;
}
async function frame() {
  vi.advanceTimersToNextFrame();
  await nextTick();
  await nextTick();
}
function press(key: string, shiftKey = false) {
  const event = new KeyboardEvent("keydown", {
    key,
    shiftKey,
    cancelable: true,
  });
  document.dispatchEvent(event);
  return event.defaultPrevented;
}

it("describes the highlighted control and restores its previous help when the guide closes", async () => {
  button.setAttribute("aria-describedby", "previous");
  const wrapper = await show();
  const help = scope.querySelector(".guide-panel p")!;
  expect(button.getAttribute("aria-describedby")).toBe(`previous ${help.id}`);
  expect(help.textContent).toBe(step.text);
  expect(document.activeElement).toBe(button);
  expect(scope.querySelector(".guide-cue")).not.toBeNull();
  expect(press("Tab")).toBe(true);
  const close = scope.querySelector<HTMLButtonElement>(".guide-panel button")!;
  expect(document.activeElement).toBe(close);
  press("Tab", true);
  expect(document.activeElement).toBe(button);
  expect(press("Enter")).toBe(false);
  expect(press("Escape")).toBe(true);
  expect(wrapper.emitted("close")).toHaveLength(1);
  wrapper.unmount();
  expect(button.getAttribute("aria-describedby")).toBe("previous");
  expect(press("Escape")).toBe(false);
});

it("keeps reading steps on the panel until the user explicitly advances or closes", async () => {
  const wrapper = await show({ ...step, action: "Continue", progress: "1/2" });
  expect(document.activeElement).toBe(scope.querySelector("h2"));
  expect(scope.querySelector(".guide-cue")).toBeNull();
  const veil = scope.querySelector(".guide-veil")!;
  veil.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  expect(wrapper.emitted("close")).toBeUndefined();
  const next = scope.querySelector<HTMLButtonElement>("footer button")!;
  press("Tab", true);
  expect(document.activeElement).toBe(next);
  next.click();
  expect(wrapper.emitted("advance")).toHaveLength(1);
  press("Tab");
  const close = scope.querySelector<HTMLButtonElement>("header button")!;
  expect(document.activeElement).toBe(close);
  close.click();
  expect(wrapper.emitted("close")).toHaveLength(1);
});

it("follows a newly opened drawer and drops its spotlight when the target disappears", async () => {
  const dialog = document.createElement("dialog");
  scope.append(dialog);
  dialog.append(button);
  await show({
    ...step,
    anchors: [
      {
        selector: "#settings",
        title: "In the drawer",
        text: "Select Settings.",
      },
    ],
  });
  expect(scope.querySelector(".guide-ring")?.getAttribute("d")).toBe("");
  dialog.open = true;
  await nextTick();
  await frame();
  expect(dialog.querySelector("h2")?.textContent).toBe("In the drawer");
  expect(dialog.querySelector(".guide-panel p")?.textContent).toBe(
    "Select Settings.",
  );
  expect(button.hasAttribute("aria-describedby")).toBe(true);
  button.remove();
  await nextTick();
  await frame();
  expect(button.hasAttribute("aria-describedby")).toBe(false);
  expect(scope.querySelector("h2")?.textContent).toBe(step.title);
  expect(scope.querySelector(".guide-cue")).toBeNull();
});

it("remeasures the spotlight when the step changes and when the anchor scrolls out of view", async () => {
  const wrapper = await show();
  const ring = scope.querySelector(".guide-ring")!;
  const previous = ring.getAttribute("d");
  await wrapper.setProps({
    step: {
      ...step,
      id: "read",
      anchors: [{ selector: "#settings", padding: 12 }],
    },
  });
  await frame();
  expect(ring.getAttribute("d")).not.toBe(previous);
  vi.spyOn(button, "getBoundingClientRect").mockReturnValue(
    new DOMRect(0, -100, 50, 30),
  );
  window.dispatchEvent(new Event("scroll"));
  await frame();
  expect(ring.getAttribute("d")).toBe("");
  expect(scope.querySelector(".guide-panel")?.textContent).toContain(
    step.title,
  );
});
