import {
  afterAll,
  afterEach,
  beforeAll,
  beforeEach,
  describe,
  expect,
  it,
  vi,
} from "vitest";
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { defineComponent, h, onMounted, onUnmounted } from "vue";
import WorkspaceLayout from "./WorkspaceLayout.vue";
import { chooseSelect } from "../../ui/select-test";
import PanePager from "./PanePager.vue";
import { resolveLayoutAction } from "../actions";
import {
  layoutLimit,
  reduceLayout,
  selectedTab,
  type LayoutState,
  type Pane,
  type LayoutIntent,
} from "../model";
import type { ViewTarget } from "../navigation";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

enableAutoUnmount(afterEach);
const observations = new Map<Element, Set<ResizeObserverCallback>>();
function measure(element: Element, width: number, height: number) {
  for (const callback of observations.get(element) ?? [])
    callback(
      [
        {
          target: element,
          contentRect: { width, height },
        } as ResizeObserverEntry,
      ],
      {} as ResizeObserver,
    );
}
async function pointer(
  element: Element,
  type: string,
  properties: Record<string, number | boolean>,
) {
  const event = new Event(type, { bubbles: true, cancelable: true });
  Object.assign(event, properties);
  element.dispatchEvent(event);
  await flushPromises();
}
const titleFor = (target: ViewTarget) =>
  target.kind === "view" ? target.contentId! : "New tab";
const pane = (id: string): Pane => ({
  id,
  navigation: {
    cursor: 0,
    entries: [
      {
        id: `${id}-entry`,
        target: { kind: "view", viewId: "file", contentId: id },
        presentation: null,
      },
    ],
  },
});
function fixture(multiple = true): LayoutState {
  return {
    activeTabId: "topic",
    closedTabs: [],
    tabs: [
      {
        id: "topic",
        name: "",
        activePaneId: "A",
        maximizedPaneId: null,
        conversationIds: [],
        panes: multiple ? [pane("A"), pane("B"), pane("C")] : [pane("A")],
        layout: multiple
          ? {
              kind: "split",
              id: "row",
              axis: "row",
              ratio: 0.5,
              first: { kind: "pane", id: "A" },
              second: {
                kind: "split",
                id: "column",
                axis: "column",
                ratio: 0.5,
                first: { kind: "pane", id: "B" },
                second: { kind: "pane", id: "C" },
              },
            }
          : { kind: "pane", id: "A" },
      },
    ],
  };
}
function render(state = fixture(), mobile = false) {
  let next = 0;
  const wrapper = mount(WorkspaceLayout, {
    attachTo: document.body,
    props: {
      state,
      mobile,
      titleFor,
      showNavigation: true,
      runAction: async (action) => {
        const intent = resolveLayoutAction(state, action);
        const limit = intent && layoutLimit(state, intent);
        if (limit) return { status: "limit", limit };
        if (!intent) return { status: "unchanged" };
        const previous = state;
        wrapper.vm.$emit("intent", intent);
        const tab = selectedTab(state);
        if (state === previous || !tab) return { status: "unchanged" };
        return {
          status: "applied",
          destination: {
            workspaceId: "workspace",
            address: { tabId: tab.id, paneId: tab.activePaneId },
            generation: 0,
            paneGeneration: 0,
          },
        };
      },
      onIntent: (intent: LayoutIntent) => {
        state = reduceLayout(state, intent, () => `generated-${++next}`);
        void wrapper.setProps({ state });
      },
    },
    slots: {
      pane: ({ pane: item, active }: { pane: Pane; active: boolean }) =>
        h("input", { "aria-label": `Body ${item.id}`, "data-active": active }),
    },
  });
  return wrapper;
}
function button(wrapper: ReturnType<typeof render>, key: string) {
  return wrapper
    .findAll("button")
    .find(
      (item) =>
        (!item.element.closest("[popover]") ||
          item.element.closest("[popover]")!.matches(":popover-open")) &&
        (item.attributes("aria-label") === `⟦layoutUi.${key}⟧` ||
          item.text() === `⟦layoutUi.${key}⟧`),
    )!;
}
function lastIntent(wrapper: ReturnType<typeof render>) {
  return wrapper.emitted("intent")?.at(-1)?.[0];
}
const browserMethods = [
  { prototype: HTMLElement.prototype, name: "scrollIntoView" },
  { prototype: HTMLDialogElement.prototype, name: "showModal" },
  { prototype: HTMLDialogElement.prototype, name: "close" },
].map((item) => ({
  ...item,
  descriptor: Object.getOwnPropertyDescriptor(item.prototype, item.name),
}));
beforeAll(() => {
  for (const { prototype, name } of browserMethods)
    Object.defineProperty(prototype, name, {
      configurable: true,
      writable: true,
      value: () => {},
    });
});
afterAll(() => {
  for (const { prototype, name, descriptor } of browserMethods) {
    if (descriptor) Object.defineProperty(prototype, name, descriptor);
    else Reflect.deleteProperty(prototype, name);
  }
});
beforeEach(() => {
  const rectangle = HTMLElement.prototype.getBoundingClientRect;
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(
    function (this: HTMLElement) {
      return this instanceof HTMLButtonElement
        ? new DOMRect(32, 32, 44, 44)
        : rectangle.call(this);
    },
  );
  observations.clear();
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(private callback: ResizeObserverCallback) {}
      observe(element: Element) {
        const callbacks = observations.get(element) ?? new Set();
        callbacks.add(this.callback);
        observations.set(element, callbacks);
      }
      unobserve(element: Element) {
        observations.get(element)?.delete(this.callback);
      }
      disconnect() {
        for (const callbacks of observations.values())
          callbacks.delete(this.callback);
      }
    },
  );
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
    callback(0);
    return 1;
  });
  vi.stubGlobal("cancelAnimationFrame", vi.fn());
  vi.stubGlobal("CSS", {
    escape: (value: string) => value.replaceAll('"', '\\"'),
  });
  vi.spyOn(HTMLElement.prototype, "scrollIntoView").mockImplementation(
    () => {},
  );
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
  document.body.replaceChildren();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("workspace layout rendering", () => {
  it("hands plugin links to the system without navigating the pane", async () => {
    const state = reduceLayout(
      fixture(false),
      { type: "open", target: { kind: "view", viewId: "garden-plan:main" } },
      () => "plugin-entry",
    );
    const wrapper = render(state);
    const link = document.createElement("a");
    const label = link.appendChild(document.createElement("span"));
    wrapper.get(".plugin-view-scroll").element.append(link);
    const click = () =>
      label.dispatchEvent(
        new MouseEvent("click", { bubbles: true, cancelable: true }),
      );
    for (const href of [
      "https://example.org/map?q=roses#bed",
      "mailto:garden@example.org?subject=Garden%20plan",
      "tel:+15550100",
      "garden://beds/2",
    ]) {
      invoke.mockClear();
      link.href = href;
      if (href.startsWith("https:")) link.target = "_blank";
      else link.removeAttribute("target");
      expect(click()).toBe(false);
      expect(invoke).toHaveBeenCalledExactlyOnceWith("open_plugin_link", {
        href,
      });
    }
    invoke.mockClear();
    link.addEventListener("click", (event) => event.preventDefault(), {
      once: true,
    });
    click();
    expect(invoke).not.toHaveBeenCalled();
    invoke.mockRejectedValueOnce("native.files.external.openFailed");
    click();
    await flushPromises();
    expect(wrapper.get("dialog.error-dialog[open]").text()).toContain(
      "native.files.external.openFailed",
    );
  });

  it("adds a named keyboard scroll target only for plugin views", async () => {
    const state = fixture(false);
    const wrapper = render(state);
    const scrollTarget = '[role="group"][aria-label^="⟦layoutUi.title"]';
    expect(wrapper.find(scrollTarget).exists()).toBe(false);

    const pluginLayout = reduceLayout(
      state,
      {
        type: "open",
        target: {
          kind: "view",
          viewId: "garden-plan:main",
          contentId: "Garden plan",
        },
      },
      () => "plugin-entry",
    );
    await wrapper.setProps({ state: pluginLayout });
    const target = wrapper.get(scrollTarget);
    expect(target.attributes("aria-label")).toContain("Garden plan");
    expect(target.attributes("tabindex")).toBe("0");

    await wrapper.setProps({ state });
    expect(wrapper.find(scrollTarget).exists()).toBe(false);
  });

  it("explains the tab limit only after an attempted creation and allows another attempt", async () => {
    let state = fixture(false);
    let next = 0;
    for (let i = 1; i < 20; i++)
      state = reduceLayout(state, { type: "new-tab" }, () => `id-${++next}`);
    const wrapper = render(state);
    expect(wrapper.get(".new-tab").attributes("disabled")).toBeUndefined();
    expect(wrapper.find(".layout-limit").exists()).toBe(false);
    expect(wrapper.find("dialog.error-dialog[open]").exists()).toBe(false);
    expect(wrapper.find('[role="alert"]').exists()).toBe(false);
    for (let attempt = 0; attempt < 2; attempt++) {
      await wrapper.get(".new-tab").trigger("click");
      const error = wrapper.get("dialog.error-dialog[open]");
      expect(error.text()).toContain("⟦layoutUi.tabLimit");
      expect(error.text()).toContain("20");
      await error.get("button").trigger("click");
      expect(wrapper.find("dialog.error-dialog[open]").exists()).toBe(false);
      expect(wrapper.find('[role="alert"]').exists()).toBe(false);
    }
    expect(wrapper.props("state").tabs).toHaveLength(20);
    expect(wrapper.emitted("intent")).toBeUndefined();
  });

  it("shows a standard error for either rejected split without adding inline messages", async () => {
    let state = fixture(false);
    let next = 0;
    for (let i = 1; i < 6; i++)
      state = reduceLayout(
        state,
        { type: "split", tabId: "topic", paneId: "A", edge: "right" },
        () => `id-${++next}`,
      );
    const wrapper = render(state);
    const trigger = wrapper.findAll(".pane-options-trigger")[0]!;
    expect(wrapper.find(".layout-limit").exists()).toBe(false);
    expect(wrapper.find("dialog.error-dialog[open]").exists()).toBe(false);
    for (const key of ["splitRight", "splitBelow"]) {
      await trigger.trigger("click");
      expect(button(wrapper, key).attributes("disabled")).toBeUndefined();
      await button(wrapper, key).trigger("click");
      const error = wrapper.get("dialog.error-dialog[open]");
      expect(error.text()).toContain("⟦layoutUi.paneLimit");
      expect(error.text()).toContain("6");
      expect(wrapper.find('[role="menu"]:popover-open').exists()).toBe(false);
      await error.trigger("cancel");
      expect(wrapper.find("dialog.error-dialog[open]").exists()).toBe(false);
      expect(document.activeElement).toBe(trigger.element);
    }
    expect(wrapper.props("state").tabs[0]?.panes).toHaveLength(6);
    expect(
      wrapper
        .emitted("intent")
        ?.some(([intent]) => (intent as LayoutIntent).type === "split") ??
        false,
    ).toBe(false);
  });
  it.each([false, true])(
    "rejects menu and overview opening attempts without consuming closed tabs (mobile: %s)",
    async (mobile) => {
      let state = fixture(false);
      let next = 0;
      const nextId = () => `id-${++next}`;
      for (let i = 1; i < 20; i++)
        state = reduceLayout(state, { type: "new-tab" }, nextId);
      state = reduceLayout(
        state,
        { type: "close-tab", tabId: state.activeTabId! },
        nextId,
      );
      state = reduceLayout(state, { type: "new-tab" }, nextId);
      const wrapper = render(state, mobile);
      for (const key of mobile ? ["newTab", "reopenTab"] : ["reopenTab"]) {
        await wrapper.get(".tab-header .tab-actions-trigger").trigger("click");
        await flushPromises();
        expect(button(wrapper, key).attributes("disabled")).toBeUndefined();
        await button(wrapper, key).trigger("click");
        expect(wrapper.get("dialog.error-dialog[open]").text()).toContain(
          "⟦layoutUi.tabLimit",
        );
        expect(wrapper.vm.back()).toBe(true);
        await flushPromises();
      }
      if (mobile) {
        await wrapper.get(".mobile-tab-trigger").trigger("click");
        for (const selector of [".sheet-new-tab", ".sheet-reopen-tab"]) {
          expect(wrapper.get(selector).attributes("disabled")).toBeUndefined();
          await wrapper.get(selector).trigger("click");
          expect(wrapper.get("dialog.error-dialog[open]").text()).toContain(
            "⟦layoutUi.tabLimit",
          );
          expect(wrapper.vm.back()).toBe(true);
          await flushPromises();
          expect(wrapper.get(selector).element.closest("dialog")?.open).toBe(
            true,
          );
        }
      }
      expect(wrapper.props("state")).toEqual(state);
      expect(wrapper.find(".layout-limit, .limit-help").exists()).toBe(false);
      expect(wrapper.emitted("intent")).toBeUndefined();
    },
  );

  it("renders panes in layout order and selects only the focused pane", async () => {
    const wrapper = render();
    expect(
      wrapper.findAll("input").map((input) => input.attributes("aria-label")),
    ).toEqual(["Body A", "Body B", "Body C"]);
    expect(wrapper.findAll('[role="separator"]')).toHaveLength(2);
    expect(wrapper.find(".topic-panel > footer").exists()).toBe(false);
    expect(
      wrapper.findAll('[role="group"][aria-label="⟦layoutUi.paneHistory⟧"]'),
    ).toHaveLength(3);
    await wrapper.get('[aria-label="Body C"]').trigger("focusin");
    expect(lastIntent(wrapper)).toEqual({
      type: "select-pane",
      tabId: "topic",
      paneId: "C",
    });
    expect(wrapper.get('[aria-label="Body C"]').attributes("data-active")).toBe(
      "true",
    );
    expect(wrapper.get('[aria-label="Body A"]').attributes("data-active")).toBe(
      "false",
    );
  });
  it("keeps the current pane selected when a history button is pressed over another pane", async () => {
    const wrapper = render();
    const other = wrapper.get('[aria-label="Body C"]');
    await pointer(other.element, "pointerdown", { button: 3 });
    expect(wrapper.props("state").tabs[0]!.activePaneId).toBe("A");
    await pointer(other.element, "pointerdown", { button: 0 });
    expect(wrapper.props("state").tabs[0]!.activePaneId).toBe("C");
  });

  it("shows the tab overview only when the strip overflows, not when a title is clipped", async () => {
    const wrapper = render();
    await flushPromises();
    const navigation = wrapper.get(".tab-navigation").element;
    const strip = wrapper.get(".topic-tabs").element;
    const label = wrapper.get(".topic-tab-select > span").element;
    const available = vi
      .spyOn(navigation, "clientWidth", "get")
      .mockReturnValue(800);
    const content = vi.spyOn(strip, "scrollWidth", "get").mockReturnValue(800);
    vi.spyOn(label, "clientWidth", "get").mockReturnValue(100);
    vi.spyOn(label, "scrollWidth", "get").mockReturnValue(300);
    measure(navigation, 800, 56);
    await flushPromises();
    expect(wrapper.find(".all-tabs").exists()).toBe(false);

    content.mockReturnValue(900);
    measure(navigation, 800, 56);
    await flushPromises();
    const overview = wrapper.get(".all-tabs");
    (overview.element as HTMLElement).focus();
    available.mockReturnValue(1000);
    content.mockReturnValue(1000);
    measure(navigation, 1000, 56);
    await flushPromises();
    expect(wrapper.find(".all-tabs").exists()).toBe(false);
    expect(document.activeElement).toBe(
      wrapper.get('[aria-selected="true"]').element,
    );
  });
  it("shows split-tab activity in the tab header without a footer", async () => {
    const wrapper = render();
    await wrapper.setProps({ hasActivity: () => true });
    expect(wrapper.find(".topic-panel > footer").exists()).toBe(false);
    expect(wrapper.find(".topic-tab .working-indicator").exists()).toBe(true);
  });
  it("keeps single-pane history in the tab header with disabled directions", async () => {
    const wrapper = render(fixture(false));
    expect(wrapper.find(".pane-toolbar").exists()).toBe(false);
    expect(wrapper.find(".layout-footer").exists()).toBe(false);
    expect(button(wrapper, "back").attributes("disabled")).toBeDefined();
    expect(button(wrapper, "forward").attributes("disabled")).toBeDefined();
    expect(wrapper.find(".tab-header .pane-history").exists()).toBe(true);
    const state = fixture(false);
    const first = state.tabs[0]!;
    await wrapper.setProps({
      state: {
        ...state,
        tabs: [
          {
            ...first,
            panes: [
              {
                ...pane("A"),
                navigation: {
                  cursor: 1,
                  entries: [
                    ...pane("A").navigation.entries,
                    {
                      id: "next-entry",
                      target: {
                        kind: "view",
                        viewId: "file",
                        contentId: "Next",
                      },
                      presentation: null,
                    },
                  ],
                },
              },
            ],
          },
        ],
      },
    });
    await button(wrapper, "back").trigger("click");
    expect(lastIntent(wrapper)).toEqual({
      type: "history",
      tabId: "topic",
      paneId: "A",
      delta: -1,
    });
  });
  it("retains visited views across tab switches and releases them on close", async () => {
    const state = fixture(false);
    const topic = state.tabs[0]!;
    const wrapper = render({
      ...state,
      tabs: [
        {
          ...topic,
          panes: [
            {
              id: "A",
              navigation: {
                cursor: 1,
                entries: [
                  ...pane("Previous").navigation.entries,
                  ...pane("A").navigation.entries,
                ],
              },
            },
          ],
        },
        {
          ...topic,
          id: "other",
          activePaneId: "B",
          panes: [pane("B")],
          layout: { kind: "pane", id: "B" },
        },
      ],
    });
    const [first, second] = wrapper.findAll('[role="tab"]');
    const body = wrapper.get<HTMLInputElement>('[aria-label="Body A"]');
    await body.setValue("Local input");
    expect(wrapper.find('[aria-label="Body B"]').exists()).toBe(false);

    await second!.trigger("click");
    await flushPromises();
    expect(body.element.isConnected).toBe(true);
    expect(body.isVisible()).toBe(false);
    expect(body.attributes("data-active")).toBe("false");
    const otherBody = wrapper.get('[aria-label="Body B"]');
    expect(otherBody.isVisible()).toBe(true);
    expect(otherBody.attributes("data-active")).toBe("true");
    expect(document.activeElement).toBe(second!.element);

    await first!.trigger("click");
    await flushPromises();
    expect(wrapper.get('[aria-label="Body A"]').element).toBe(body.element);
    expect(body.isVisible()).toBe(true);
    expect(body.element.value).toBe("Local input");
    expect(otherBody.isVisible()).toBe(false);

    await wrapper.vm.runShortcut({ type: "close-tab", tabId: "other" });
    expect(otherBody.element.isConnected).toBe(false);
    await wrapper.vm.runShortcut({ type: "reopen-tab" });
    expect(wrapper.get('[aria-label="Body B"]').element).not.toBe(
      otherBody.element,
    );

    wrapper.vm.$emit("intent", {
      type: "history",
      tabId: "topic",
      paneId: "A",
      delta: -1,
    });
    await flushPromises();
    expect(wrapper.find('[aria-label="Body A"]').exists()).toBe(false);
    await first!.trigger("click");
    await flushPromises();
    expect(wrapper.get('[aria-label="Body A"]').element).not.toBe(body.element);
  });
  it("keys the supplied view by navigation entry, not merely the pane", async () => {
    const mounted: string[] = [],
      unmounted: string[] = [];
    const Body = defineComponent({
      props: { entry: { type: String, required: true } },
      setup(props) {
        const identity = props.entry;
        onMounted(() => mounted.push(identity));
        onUnmounted(() => unmounted.push(identity));
        return () => h("div", props.entry);
      },
    });
    const state = fixture(false);
    const wrapper = mount(WorkspaceLayout, {
      props: {
        state,
        titleFor,
        runAction: async () => ({ status: "unchanged" }),
      },
      slots: {
        pane: ({ pane: item }: { pane: Pane }) =>
          h(Body, {
            entry: item.navigation.entries[item.navigation.cursor]!.id,
          }),
      },
    });
    await wrapper.setProps({
      state: {
        ...state,
        tabs: [
          {
            ...state.tabs[0]!,
            panes: [
              {
                ...pane("A"),
                navigation: {
                  cursor: 0,
                  entries: [
                    {
                      id: "different-entry",
                      target: { kind: "empty" },
                      presentation: null,
                    },
                  ],
                },
              },
            ],
          },
        ],
      },
    });
    expect(mounted).toEqual(["A-entry", "different-entry"]);
    expect(unmounted).toEqual(["A-entry"]);
  });
  it("projects only the active pane below 660px and restores the untouched tree", async () => {
    const wrapper = render();
    const original = wrapper.props("state");
    const body = wrapper.get<HTMLInputElement>('[aria-label="Body A"]');
    body.element.focus();
    await body.setValue("Local input");
    measure(wrapper.element, 659, 540);
    await flushPromises();
    expect(
      wrapper
        .findAll("input")
        .filter((input) => input.isVisible())
        .map((input) => input.attributes("aria-label")),
    ).toEqual(["Body A"]);
    expect(document.activeElement).toBe(body.element);
    expect(wrapper.find(".pane-pager").exists()).toBe(true);
    expect(wrapper.find(".pane-toolbar").exists()).toBe(false);
    await wrapper
      .get('.pane-pager [aria-current="true"]')
      .trigger("keydown", { key: "ArrowRight" });
    expect(lastIntent(wrapper)).toEqual({
      type: "select-pane",
      tabId: "topic",
      paneId: "B",
    });
    expect(body.isVisible()).toBe(false);
    expect(wrapper.get('[aria-label="Body B"]').isVisible()).toBe(true);
    measure(wrapper.element, 660, 540);
    await flushPromises();
    expect(wrapper.findAll("input").every((input) => input.isVisible())).toBe(
      true,
    );
    expect(wrapper.get('[aria-label="Body A"]').element).toBe(body.element);
    expect(body.element.value).toBe("Local input");
    expect(wrapper.props("state").tabs[0]!.layout).toEqual(
      original.tabs[0]!.layout,
    );
    expect(wrapper.findAll('[role="separator"]')).toHaveLength(2);
  });
  it("reserves the status corner only for a matching unobstructed folding display", async () => {
    const wrapper = render(fixture(false), true);
    const surface = document.documentElement;
    const window = wrapper.element as HTMLElement;
    try {
      measure(window, 951, 553);
      surface.dataset.displayBar = "951:16:807:20";
      await flushPromises();
      expect(wrapper.classes()).not.toContain("inset-tabs");
      surface.dataset.displayDivision = "flat";
      await flushPromises();
      expect(window.style.getPropertyValue("--bar-right")).toBe("144px");
      surface.dataset.displayBar = "951:144:935:20";
      surface.dataset.displayDivision = "x:455.5:495.5";
      await flushPromises();
      expect(window.style.getPropertyValue("--bar-left")).toBe("144px");
      expect(window.style.getPropertyValue("--book-edge")).toBe("311.5px");
      for (const bar of [
        "",
        "951:16:807:NaN",
        "951:0:951:0",
        "951:200:900:20",
        "951:16:690:20",
        "951:16:620:20",
      ]) {
        surface.dataset.displayBar = bar;
        await flushPromises();
        expect(wrapper.classes()).not.toContain("inset-tabs");
      }
      surface.dataset.displayBar = "951:16:807:20";
      measure(window, 469, 553);
      await flushPromises();
      expect(wrapper.classes()).not.toContain("inset-tabs");
    } finally {
      delete surface.dataset.displayBar;
      delete surface.dataset.displayDivision;
    }
  });
  it("fits nested panes on a folding display without changing the saved layout", async () => {
    const state = fixture();
    const wrapper = render(state, true);
    const surface = document.documentElement;
    try {
      measure(wrapper.element, 867, 635);
      await flushPromises();
      expect(wrapper.find(".pane-pager").exists()).toBe(true);
      surface.dataset.displayDivision = "flat";
      await flushPromises();
      expect(wrapper.findAll(".pane-toolbar")).toHaveLength(3);
      surface.dataset.displayDivision = "x:455.5:495.5";
      await flushPromises();
      expect(wrapper.findAll(".layout-divider")).toHaveLength(1);
      expect(wrapper.get('[data-pane="A"]').attributes("style")).toContain(
        "width: 437.5px",
      );
      measure(wrapper.element, 867, 375);
      await flushPromises();
      expect(wrapper.find(".pane-pager").exists()).toBe(true);
      surface.dataset.displayDivision = "flat";
      measure(wrapper.element, 867, 635);
      await flushPromises();
      expect(wrapper.findAll(".layout-divider")).toHaveLength(2);
      expect(wrapper.emitted("intent")).toBeUndefined();
    } finally {
      delete surface.dataset.displayDivision;
    }
  });
  it("mounts panes for the first time only when shown in a narrow tab", async () => {
    const wrapper = render(fixture(), true);
    expect(
      wrapper
        .findAll(".pane-body input")
        .map((input) => input.attributes("aria-label")),
    ).toEqual(["Body A"]);
    await wrapper
      .get('.pane-pager [aria-current="true"]')
      .trigger("keydown", { key: "ArrowRight" });
    expect(
      wrapper
        .findAll(".pane-body input")
        .map((input) => input.attributes("aria-label")),
    ).toEqual(["Body A", "Body B"]);
    expect(wrapper.get('[aria-label="Body A"]').isVisible()).toBe(false);
    expect(wrapper.get('[aria-label="Body B"]').isVisible()).toBe(true);
  });
  it("exposes navigation only when requested and does not consume plain Android Back", async () => {
    const wrapper = render(fixture(false));
    await wrapper
      .get('[aria-label="⟦navigation.openNavigation⟧"]')
      .trigger("click");
    expect(wrapper.emitted("navigation")?.[0]?.[0]).toBeInstanceOf(MouseEvent);
    expect(wrapper.vm.back()).toBe(false);
    await wrapper.setProps({ showNavigation: false, mobile: true });
    expect(
      wrapper.find('[aria-label="⟦navigation.openNavigation⟧"]').exists(),
    ).toBe(false);
  });
  it("renames without changing automatic names when the title is unchanged, and returns focus", async () => {
    const wrapper = render(fixture(false));
    const tab = wrapper.get('[role="tab"]');
    await tab.trigger("dblclick");
    expect((wrapper.get("dialog").element as HTMLDialogElement).open).toBe(
      true,
    );
    expect(document.activeElement).toBe(wrapper.get("dialog input").element);
    await wrapper.get("form").trigger("submit");
    expect(lastIntent(wrapper)).toEqual({
      type: "rename-tab",
      tabId: "topic",
      name: "",
    });
    await flushPromises();
    expect(document.activeElement).toBe(tab.element);
    await tab.trigger("dblclick");
    await wrapper.get("dialog input").setValue("Research");
    await wrapper.get("form").trigger("submit");
    expect(wrapper.get('[role="tab"]').text()).toBe("Research");
    await tab.trigger("dblclick");
    await wrapper.get("dialog input").setValue("");
    await wrapper.get("form").trigger("submit");
    expect(wrapper.get('[role="tab"]').text()).toBe("A");
  });
  it("supports keyboard tab selection and close/reopen without deleting pane histories", async () => {
    let state = fixture(false);
    state = {
      ...state,
      tabs: [...state.tabs, { ...state.tabs[0]!, id: "other", name: "Other" }],
    };
    const wrapper = render(state);
    await wrapper.get('[role="tab"]').trigger("keydown", { key: "End" });
    expect(lastIntent(wrapper)).toEqual({ type: "select-tab", tabId: "other" });
    await wrapper.get(".topic-tab.selected .tab-close").trigger("click");
    await flushPromises();
    expect(wrapper.findAll('[role="tab"]')).toHaveLength(1);
    expect(document.activeElement).toBe(wrapper.get('[role="tab"]').element);
    await button(wrapper, "tabOptions").trigger("click");
    await flushPromises();
    await flushPromises();
    await button(wrapper, "reopenTab").trigger("click");
    expect(lastIntent(wrapper)).toEqual({ type: "reopen-tab" });
    expect(wrapper.props("state").tabs[1]!.panes).toEqual(state.tabs[1]!.panes);
  });
  it("closes an inactive tab directly without selecting it", async () => {
    const state = fixture(false);
    const wrapper = render({
      ...state,
      tabs: [...state.tabs, { ...state.tabs[0]!, id: "other", name: "Other" }],
    });
    await wrapper.get(".topic-tab:not(.selected) .tab-close").trigger("click");
    expect(lastIntent(wrapper)).toEqual({ type: "close-tab", tabId: "other" });
    expect(wrapper.props("state").activeTabId).toBe("topic");
    await flushPromises();
    expect(document.activeElement).toBe(wrapper.get('[role="tab"]').element);
  });
  it.each([false, true])(
    "middle-click closes the addressed tab and retains its history (compact: %s)",
    async (compact) => {
      const state = fixture(false);
      const other = { ...state.tabs[0]!, id: "other", name: "Other" };
      const wrapper = render(
        {
          ...state,
          tabs: [...state.tabs, other],
          activeTabId: compact ? "other" : "topic",
        },
        compact,
      );
      const target = wrapper.get(
        compact
          ? ".mobile-tab-trigger"
          : ".topic-tab:not(.selected) [role=tab]",
      );
      await target.trigger("mousedown", { button: 1 });
      await flushPromises();
      const updated = wrapper.props("state");
      expect(updated.tabs.map(({ id }) => id)).toEqual(["topic"]);
      expect(updated.activeTabId).toBe("topic");
      expect(updated.closedTabs).toEqual([{ tab: other, index: 1 }]);
    },
  );

  it("offers bulk closing and skips unavailable actions in menu keyboard navigation", async () => {
    const state = fixture(false);
    const wrapper = render({
      ...state,
      tabs: [...state.tabs, { ...state.tabs[0]!, id: "other", name: "Other" }],
    });
    await button(wrapper, "tabOptions").trigger("click");
    await flushPromises();
    await button(wrapper, "closeOtherTabs").trigger("click");
    expect(lastIntent(wrapper)).toEqual({
      type: "close-other-tabs",
      tabId: "topic",
    });
    expect(wrapper.props("state").tabs).toHaveLength(1);
    await button(wrapper, "tabOptions").trigger("click");
    await flushPromises();
    await flushPromises();
    expect(
      button(wrapper, "closeOtherTabs").attributes("disabled"),
    ).toBeDefined();
    expect(button(wrapper, "closeTab")).toBeUndefined();
    await button(wrapper, "renameAction").trigger("keydown", {
      key: "ArrowDown",
    });
    expect(document.activeElement).toBe(
      button(wrapper, "closeAllTabs").element,
    );
    await button(wrapper, "closeAllTabs").trigger("click");
    expect(wrapper.props("state").tabs).toHaveLength(1);
    expect(wrapper.get('[role="tab"]').text()).toBe("New tab");
  });
  it("keeps the overview open while renaming or closing an inactive tab", async () => {
    const state = fixture(false);
    const wrapper = render(
      {
        ...state,
        tabs: [
          ...state.tabs,
          { ...state.tabs[0]!, id: "other", name: "Other" },
        ],
      },
      true,
    );
    await wrapper.get(".mobile-tab-trigger").trigger("click");
    await wrapper.get('[data-tab-actions="other"] > button').trigger("click");
    await flushPromises();
    await button(wrapper, "renameAction").trigger("click");
    await wrapper.get("dialog input").setValue("Notes");
    await wrapper.get("form").trigger("submit");
    await flushPromises();
    expect(wrapper.props("state").activeTabId).toBe("topic");
    expect(wrapper.findAll(".tab-sheet-row")).toHaveLength(2);
    expect(document.activeElement).toBe(
      wrapper.get('[data-tab-actions="other"] > button').element,
    );
    await wrapper.get('[data-tab-actions="other"] > button').trigger("click");
    await flushPromises();
    await button(wrapper, "closeTab").trigger("click");
    await flushPromises();
    expect(wrapper.findAll(".tab-sheet-row")).toHaveLength(1);
    expect((wrapper.get("dialog").element as HTMLDialogElement).open).toBe(
      true,
    );
    expect(document.activeElement).toBe(
      wrapper.get('[data-tab-actions="topic"] > button').element,
    );
    expect(wrapper.vm.back()).toBe(true);
    expect(wrapper.vm.back()).toBe(false);
  });
  it("dismisses a tab menu before the overview on Android Back", async () => {
    const state = fixture(false);
    const wrapper = render(
      { ...state, tabs: [...state.tabs, { ...state.tabs[0]!, id: "other" }] },
      true,
    );
    await wrapper.get(".mobile-tab-trigger").trigger("click");
    await wrapper.get('[data-tab-actions="topic"] > button').trigger("click");
    await flushPromises();
    expect(wrapper.vm.back()).toBe(true);
    await flushPromises();
    expect(
      wrapper
        .findAll('[role="menu"]')
        .filter((menu) => menu.element.matches(":popover-open")),
    ).toHaveLength(0);
    expect((wrapper.get("dialog").element as HTMLDialogElement).open).toBe(
      true,
    );
    expect(wrapper.vm.back()).toBe(true);
    expect((wrapper.get("dialog").element as HTMLDialogElement).open).toBe(
      false,
    );
  });
  it("opens pane options from the narrow tab menu and returns focus on Back", async () => {
    const wrapper = render(fixture(false), true);
    const trigger = wrapper.get(".tab-actions-trigger");
    await trigger.trigger("click");
    await button(wrapper, "paneOptions").trigger("click");
    await flushPromises();
    const menu = wrapper.get(
      '[role="menu"][aria-label="⟦layoutUi.paneOptions⟧"]',
    );
    expect(menu.element.matches(":popover-open")).toBe(true);
    const first = menu.get('[role="menuitem"]');
    expect(first.text()).toBe("⟦layoutUi.splitRight⟧");
    expect(document.activeElement).toBe(first.element);

    expect(wrapper.vm.back()).toBe(true);
    await flushPromises();
    expect(menu.element.matches(":popover-open")).toBe(false);
    expect(document.activeElement).toBe(trigger.element);
  });
  it("focuses the last pane option on ArrowUp and dismisses the menu if its pane closes", async () => {
    const wrapper = render();
    const trigger = wrapper.get(
      '[data-pane="A"] .pane-toolbar [aria-expanded]',
    );
    await trigger.trigger("keydown", { key: "ArrowUp" });
    await flushPromises();
    const menu = wrapper.get(
      '[role="menu"][aria-label="⟦layoutUi.paneOptions⟧"]',
    );
    const last = menu.findAll('[role="menuitem"]').at(-1)!;
    expect(last.text()).toBe("⟦layoutUi.maximize⟧");
    expect(document.activeElement).toBe(last.element);

    await wrapper.setProps({
      state: reduceLayout(
        wrapper.props("state"),
        { type: "close-pane", tabId: "topic", paneId: "A" },
        () => "unused",
      ),
    });
    await flushPromises();
    expect(menu.element.matches(":popover-open")).toBe(false);
    expect(wrapper.vm.back()).toBe(false);
  });
  it("provides a keyboard move alternative and non-destructive maximize", async () => {
    const wrapper = render();
    await wrapper.get('[data-pane="A"] .pane-options-trigger').trigger("click");
    await button(wrapper, "movePane").trigger("click");
    expect(wrapper.findAll(".move-pane-form .situate-select")).toHaveLength(2);
    await chooseSelect(wrapper, '[role="combobox"][id$="-move-target"]', "C");
    await chooseSelect(
      wrapper,
      '[role="combobox"][id$="-move-position"]',
      "top",
    );
    await wrapper.get("dialog form").trigger("submit");
    expect(lastIntent(wrapper)).toEqual({
      type: "move",
      tabId: "topic",
      paneId: "A",
      targetPaneId: "C",
      edge: "top",
    });
    const arrangement = wrapper.props("state").tabs[0]!.layout;
    await wrapper.get('[data-pane="A"] .pane-options-trigger').trigger("click");
    await button(wrapper, "maximize").trigger("click");
    expect(
      wrapper.findAll(".pane-tile").filter((tile) => tile.isVisible()),
    ).toHaveLength(1);
    expect(wrapper.find(".maximized-pane-header").exists()).toBe(true);
    expect(wrapper.find(".pane-toolbar, .layout-footer").exists()).toBe(false);
    expect(wrapper.props("state").tabs[0]!.layout).toEqual(arrangement);
    await button(wrapper, "restore").trigger("click");
    expect(wrapper.findAll(".pane-tile")).toHaveLength(3);
  });
  it("switches maximized panes and handles system Back before leaving the layout", async () => {
    const state = reduceLayout(
      fixture(),
      { type: "maximize", tabId: "topic", paneId: "A" },
      () => "unused",
    );
    const arrangement = structuredClone(state.tabs[0]!.layout);
    const wrapper = render(state, true);
    await wrapper.get(".switch-pane").trigger("click");
    await flushPromises();
    const dialog = wrapper.get(".maximized-pane-dialog")
      .element as HTMLDialogElement;
    expect(dialog.open).toBe(true);
    expect(document.activeElement).toBe(
      wrapper.get('.maximized-pane-list [aria-current="true"]').element,
    );
    expect(wrapper.vm.back()).toBe(true);
    expect(dialog.open).toBe(false);
    expect(document.activeElement).toBe(wrapper.get(".switch-pane").element);
    expect(wrapper.vm.back()).toBe(false);
    await wrapper.get(".switch-pane").trigger("click");
    await wrapper.findAll(".maximized-pane-list button")[2]!.trigger("click");
    await flushPromises();
    expect(wrapper.props("state").tabs[0]).toMatchObject({
      activePaneId: "C",
      maximizedPaneId: "C",
      layout: arrangement,
    });
    expect(wrapper.get(".switch-pane").text()).toBe("C");
    expect(document.activeElement).toBe(wrapper.get(".switch-pane").element);
    expect(dialog.open).toBe(false);
    await button(wrapper, "restore").trigger("click");
    await flushPromises();
    expect(wrapper.find(".maximized-pane-header").exists()).toBe(false);
    expect(wrapper.find(".pane-pager").exists()).toBe(true);
    expect(wrapper.props("state").tabs[0]!.layout).toEqual(arrangement);
    expect(document.activeElement).toBe(
      wrapper.get('.pane-pager [aria-current="true"]').element,
    );
  });
  it.each(["new-tab", "close-pane"] as const)(
    "dismisses Move pane when %s changes its source",
    async (type) => {
      const wrapper = render();
      await wrapper
        .get('[data-pane="A"] .pane-options-trigger')
        .trigger("click");
      await button(wrapper, "movePane").trigger("click");
      const dialog = wrapper.get(".topic-dialog").element as HTMLDialogElement;
      expect(dialog.open).toBe(true);
      let next = 0;
      await wrapper.setProps({
        state: reduceLayout(
          wrapper.props("state"),
          type === "new-tab" ? { type } : { type, tabId: "topic", paneId: "A" },
          () => `replacement-${++next}`,
        ),
      });
      expect(dialog.open).toBe(false);
      expect(wrapper.find(".move-pane-form").exists()).toBe(false);
    },
  );
  it("closes the pane selector when its tab is replaced", async () => {
    const state = reduceLayout(
      fixture(),
      { type: "maximize", tabId: "topic", paneId: "A" },
      () => "unused",
    );
    const wrapper = render(state);
    await wrapper.get(".switch-pane").trigger("click");
    const dialog = wrapper.get(".maximized-pane-dialog")
      .element as HTMLDialogElement;
    expect(dialog.open).toBe(true);
    await wrapper.setProps({
      state: {
        ...state,
        activeTabId: "other",
        tabs: [{ ...state.tabs[0]!, id: "other" }],
      },
    });
    expect(dialog.open).toBe(false);
    expect(wrapper.vm.back()).toBe(false);
  });
  function renderTwoTabs() {
    const state = fixture(false);
    return render({
      ...state,
      tabs: [
        state.tabs[0]!,
        {
          ...state.tabs[0]!,
          id: "inbox",
          name: "Inbox",
          activePaneId: "D",
          panes: [pane("D")],
          layout: { kind: "pane", id: "D" },
        },
      ],
    });
  }
  it("marks the drop side and moves the inactive tab without taking focus from the pane", async () => {
    const wrapper = renderTwoTabs();
    const [target, source] = wrapper.findAll(".topic-tab");
    const title = source!.get('[role="tab"]');
    vi.spyOn(target!.element, "getBoundingClientRect").mockReturnValue(
      new DOMRect(10, 0, 100, 48),
    );
    const input = wrapper.get<HTMLInputElement>('[aria-label="Body A"]');
    input.element.focus();

    const dataTransfer = {
      setData: vi.fn(),
      effectAllowed: "",
      dropEffect: "",
    };
    await title.trigger("dragstart", { dataTransfer });
    expect(dataTransfer.effectAllowed).toBe("move");
    await target!.trigger("dragover", { clientX: 75, dataTransfer });
    expect(target!.attributes("data-drop-position")).toBe("after");
    await target!.trigger("dragleave", {
      relatedTarget: target!.get('[role="tab"]').element,
    });
    expect(target!.attributes("data-drop-position")).toBe("after");
    await target!.trigger("dragover", { clientX: 25, dataTransfer });
    expect(target!.attributes("data-drop-position")).toBe("before");
    await target!.trigger("drop", { clientX: 25, dataTransfer });
    await flushPromises();

    expect(wrapper.findAll('[role="tab"]').map((tab) => tab.text())).toEqual([
      "Inbox",
      "A",
    ]);
    expect(wrapper.get('[role="tab"][aria-selected="true"]').text()).toBe("A");
    expect(wrapper.find("[data-drop-position]").exists()).toBe(false);
    expect(document.activeElement).toBe(input.element);
  });
  it("clears cancelled tab drags and ignores later drops", async () => {
    const wrapper = renderTwoTabs();
    const [target, source] = wrapper.findAll(".topic-tab");
    const title = source!.get('[role="tab"]');
    vi.spyOn(target!.element, "getBoundingClientRect").mockReturnValue(
      new DOMRect(10, 0, 100, 48),
    );
    await target!.trigger("dragover");
    expect(wrapper.find("[data-drop-position]").exists()).toBe(false);

    const dataTransfer = { setData: vi.fn() };
    await title.trigger("dragstart", { dataTransfer });
    await target!.trigger("dragover", { clientX: 25 });
    expect(target!.attributes("data-drop-position")).toBe("before");
    await target!.trigger("dragleave");
    expect(wrapper.find("[data-drop-position]").exists()).toBe(false);
    await title.trigger("dragend");
    await target!.trigger("drop", { clientX: 25 });
    expect(lastIntent(wrapper)).toBeUndefined();

    await title.trigger("dragstart", { dataTransfer });
    await target!.trigger("dragover", { clientX: 25 });
    expect(wrapper.vm.back()).toBe(true);
    await target!.trigger("drop", { clientX: 25 });
    expect(lastIntent(wrapper)).toBeUndefined();
    expect(wrapper.find("[data-drop-position]").exists()).toBe(false);
  });
  it("moves the selected tab one position by shortcut and keeps its focus", async () => {
    const wrapper = renderTwoTabs();
    const active = wrapper.get<HTMLButtonElement>(
      '[role="tab"][aria-selected="true"]',
    );
    active.element.focus();
    const move = (delta: -1 | 1) =>
      wrapper.vm.runShortcut({ type: "move-active-tab", delta });
    expect((await move(-1)).status).toBe("unchanged");
    expect((await move(1)).status).toBe("applied");
    expect(wrapper.findAll('[role="tab"]').map((tab) => tab.text())).toEqual([
      "Inbox",
      "A",
    ]);
    expect(document.activeElement).toBe(active.element);
    expect((await move(1)).status).toBe("unchanged");
    expect((await move(-1)).status).toBe("applied");
    expect(wrapper.findAll('[role="tab"]').map((tab) => tab.text())).toEqual([
      "A",
      "Inbox",
    ]);
    expect(document.activeElement).toBe(active.element);
  });
  it("moves a dragged pane to a spatial drop edge using IDs from props", async () => {
    const wrapper = render();
    await wrapper
      .get('[data-pane="A"] .pane-grip')
      .trigger("dragstart", { dataTransfer: { setData: vi.fn() } });
    await wrapper.get('[data-pane="C"] .drop-bottom').trigger("drop");
    expect(lastIntent(wrapper)).toEqual({
      type: "move",
      tabId: "topic",
      paneId: "A",
      targetPaneId: "C",
      edge: "bottom",
    });
    expect(wrapper.find(".drop-targets").exists()).toBe(false);
  });
  it("limits divider keyboard resizing to nested geometry rather than fixed percentages", async () => {
    const wrapper = render();
    await flushPromises();
    measure(wrapper.get(".layout-canvas").element, 1010, 800);
    await flushPromises();
    const handle = wrapper.get(
      '[role="separator"][aria-orientation="vertical"]',
    );
    expect(handle.attributes("aria-valuemin")).toBe("280");
    expect(handle.attributes("aria-valuemax")).toBe("720");
    expect(handle.attributes("aria-controls")).toBe(
      wrapper.get('[data-pane="A"]').attributes("id"),
    );
    const nested = wrapper.get(
      '[role="separator"][aria-orientation="horizontal"]',
    );
    expect(nested.attributes("aria-valuemin")).toBe("240");
    expect(nested.attributes("aria-valuemax")).toBe("550");
    await handle.trigger("keydown", { key: "Home" });
    expect(lastIntent(wrapper)).toEqual({
      type: "resize",
      tabId: "topic",
      splitId: "row",
      ratio: 0.28,
    });
    await handle.trigger("keydown", { key: "End" });
    expect(lastIntent(wrapper)).toEqual({
      type: "resize",
      tabId: "topic",
      splitId: "row",
      ratio: 0.72,
    });
    await handle.trigger("dblclick");
    expect(lastIntent(wrapper)).toEqual({
      type: "resize",
      tabId: "topic",
      splitId: "row",
      ratio: 0.5,
    });
  });
  it("commits pointer resizing only on release and cancels interrupted drags", async () => {
    const wrapper = render();
    await flushPromises();
    measure(wrapper.get(".layout-canvas").element, 1010, 800);
    const handle = wrapper.findAll('[role="separator"]')[0]!;
    let captured = false;
    Object.assign(handle.element, {
      setPointerCapture: () => {
        captured = true;
      },
      hasPointerCapture: () => captured,
      releasePointerCapture: () => {
        captured = false;
      },
    });
    await flushPromises();
    await pointer(handle.element, "pointerdown", {
      button: 0,
      pointerId: 1,
      clientX: 605,
      clientY: 20,
    });
    await pointer(handle.element, "pointermove", {
      pointerId: 1,
      clientX: 705,
      clientY: 20,
    });
    expect(wrapper.emitted("intent")).toBeUndefined();
    expect(handle.attributes("aria-valuenow")).toBe("600");
    await pointer(handle.element, "pointerup", {
      pointerId: 1,
      clientX: 705,
      clientY: 20,
    });
    expect(lastIntent(wrapper)).toEqual({
      type: "resize",
      tabId: "topic",
      splitId: "row",
      ratio: 0.6,
    });
    await pointer(handle.element, "pointerdown", {
      button: 0,
      pointerId: 2,
      clientX: 705,
      clientY: 20,
    });
    await pointer(handle.element, "pointermove", {
      pointerId: 2,
      clientX: 450,
      clientY: 20,
    });
    await pointer(handle.element, "pointercancel", { pointerId: 2 });
    expect(wrapper.emitted("intent")).toHaveLength(1);
    expect(handle.attributes("aria-valuenow")).toBe("600");
    expect(captured).toBe(false);
    await pointer(handle.element, "pointerdown", {
      button: 0,
      pointerId: 3,
      clientX: 705,
      clientY: 20,
    });
    await pointer(handle.element, "pointermove", {
      pointerId: 3,
      clientX: 650,
      clientY: 20,
    });
    await handle.trigger("keydown", { key: "Escape" });
    expect(wrapper.emitted("intent")).toHaveLength(1);
    expect(handle.attributes("aria-valuenow")).toBe("600");
    expect(captured).toBe(false);
  });
  it("splits a pane into an empty host destination and resets the last closed pane", async () => {
    const wrapper = render(fixture(false));
    await wrapper.get(".pane-options-trigger").trigger("click");
    await button(wrapper, "splitBelow").trigger("click");
    expect(lastIntent(wrapper)).toEqual({
      type: "split",
      tabId: "topic",
      paneId: "A",
      edge: "bottom",
    });
    expect(wrapper.findAll(".pane-tile")).toHaveLength(2);
    const added = wrapper.props("state").tabs[0]!.panes[1]!;
    expect(added.navigation.entries[0]!.target).toEqual({ kind: "empty" });
    await wrapper
      .get(`[data-pane="${added.id}"] [aria-label="⟦layoutUi.closePane⟧"]`)
      .trigger("click");
    expect(wrapper.findAll(".pane-tile")).toHaveLength(1);
    await wrapper.get(".pane-options-trigger").trigger("click");
    await button(wrapper, "closePane").trigger("click");
    expect(wrapper.findAll('[role="tab"]')).toHaveLength(1);
    expect(
      wrapper.props("state").tabs[0]!.panes[0]!.navigation.entries[0]!.target,
    ).toEqual({ kind: "empty" });
  });
  it("offers reopening when the final tab is closed", async () => {
    const wrapper = render(fixture(false));
    await wrapper.get(".tab-close").trigger("click");
    expect(wrapper.get('[role="tab"]').text()).toBe("New tab");
    await flushPromises();
    expect(document.activeElement).toBe(wrapper.get('[role="tab"]').element);
    await button(wrapper, "tabOptions").trigger("click");
    await flushPromises();
    await button(wrapper, "reopenTab").trigger("click");
    expect(wrapper.get('[role="tab"][aria-selected="true"]').text()).toBe("A");
    expect(
      wrapper.findAll("input").filter((input) => input.isVisible()),
    ).toHaveLength(1);
  });
  it("uses distinct accessible IDs across renderer instances", () => {
    const runAction = async () => ({ status: "unchanged" }) as const;
    const host = mount(
      defineComponent({
        setup: () => () =>
          h("div", [
            h(WorkspaceLayout, { state: fixture(false), titleFor, runAction }),
            h(WorkspaceLayout, { state: fixture(false), titleFor, runAction }),
          ]),
      }),
    );
    const [first, second] = host.findAllComponents(WorkspaceLayout) as [
      ReturnType<typeof render>,
      ReturnType<typeof render>,
    ];
    const ids = [...first.findAll("[id]"), ...second.findAll("[id]")].map(
      (node) => node.attributes("id"),
    );
    expect(new Set(ids).size).toBe(ids.length);
    for (const wrapper of [first, second]) {
      expect(wrapper.get('[role="tab"]').attributes("aria-controls")).toBe(
        wrapper.get('[role="tabpanel"]').attributes("id"),
      );
    }
  });
});

describe("narrow pane title gestures", () => {
  it("advances at most one pane, never wraps, and ignores vertical or cancelled gestures", async () => {
    const wrapper = mount(PanePager, {
      props: {
        panes: [
          { id: "A", title: "A" },
          { id: "B", title: "B" },
          { id: "C", title: "C" },
        ],
        active: "A",
      },
    });
    const strip = wrapper.get(".pager-viewport");
    Object.assign(strip.element, {
      setPointerCapture: vi.fn(),
      hasPointerCapture: () => false,
      releasePointerCapture: vi.fn(),
    });
    measure(strip.element, 390, 44);
    const gesture = async (x: number, y = 0, cancel = false) => {
      await pointer(strip.element, "pointerdown", {
        isPrimary: true,
        button: 0,
        pointerId: 1,
        clientX: 200,
        clientY: 20,
      });
      await pointer(strip.element, "pointermove", {
        pointerId: 1,
        clientX: 200 + x,
        clientY: 20 + y,
      });
      await pointer(strip.element, cancel ? "pointercancel" : "pointerup", {
        pointerId: 1,
      });
    };
    await gesture(180);
    expect(wrapper.emitted("select")).toBeUndefined();
    await gesture(-10);
    await gesture(-100, 150);
    await gesture(-100, 0, true);
    expect(wrapper.emitted("select")).toBeUndefined();
    await gesture(-900);
    expect(wrapper.emitted("select")).toEqual([["B"]]);
    await wrapper.setProps({ active: "C" });
    await gesture(-180);
    await strip.trigger("keydown", { key: "ArrowRight" });
    expect(wrapper.emitted("select")).toHaveLength(1);
    await strip.trigger("keydown", { key: "Home" });
    expect(wrapper.emitted("select")?.at(-1)).toEqual(["A"]);
  });
});
