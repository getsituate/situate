import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { enableAutoUnmount, flushPromises, mount } from "@vue/test-utils";
import { defineComponent, h, inject, nextTick, type PropType } from "vue";
import { closeChats } from "../ai/chat";
import { releaseWorkspace, retainedWorkspaces } from "../files/sessions";
import { MAX_OPEN_TABS } from "../layout/limits";
import type { Pane } from "../layout/model";
import { currentEntry } from "../layout/navigation";
import {
  retainWorkspaceUi,
  workspaceUi,
  type WorkspaceUi,
} from "../layout/runtime";
import {
  ensureFirstDayLoaded,
  startFirstStep,
  startFirstStepKey,
} from "../onboarding/first-day";
import GuideOverlay from "../onboarding/GuideOverlay.vue";
import {
  createWorkspaceContextChat,
  readWorkspaceDocument,
  workspaceContextTarget,
  type WorkspaceContextChat,
} from "../settings/workspace-context";
import AppShell from "./AppShell.vue";

vi.mock("@tauri-apps/api/core", () => ({
  isTauri: () => false,
  invoke: vi.fn(async (command, args) => {
    if (command === "mail_migration") return null;
    if (command === "layout_load") return { revision: null, data: null };
    if (command === "layout_save")
      return { revision: "saved", data: args.data };
    return [];
  }),
}));
vi.mock("../onboarding/first-day", { spy: true });
vi.mock("../settings/workspace-context", { spy: true });

const Settings = defineComponent({
  props: {
    onWorkspaceContextChat: {
      type: Function as PropType<
        (request: WorkspaceContextChat) => Promise<void>
      >,
      required: true,
    },
  },
  template:
    '<div data-working-method-document><h3 tabindex="-1">Working method</h3></div>',
});
const Host = defineComponent({
  inheritAttrs: false,
  props: {
    pane: { type: Object as () => Pane, required: true },
    ui: { type: Object as () => WorkspaceUi, required: true },
    focusConversation: String,
  },
  setup(props, { slots }) {
    const start = inject(startFirstStepKey)!;
    return {
      start,
      renderPane() {
        const entry = currentEntry(props.pane.navigation);
        if (entry.target.kind === "view")
          return slots.settings!({
            component: Settings,
            entry,
            ticket: props.ui.session.capture(),
          });
        return h("div", [
          h("h2", { "data-first-steps-heading": "", tabindex: -1 }),
          h("div", { class: "chat-composer" }, [h("textarea")]),
          ...["workingMethod", "captureTask"].map((id) =>
            h("button", { "data-first-step": id }),
          ),
        ]);
      },
    };
  },
  render() {
    return this.renderPane();
  },
});

enableAutoUnmount(afterEach);
beforeEach(() => {
  vi.stubGlobal("matchMedia", () => ({
    matches: false,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
  }));
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
  vi.mocked(ensureFirstDayLoaded).mockResolvedValue({
    record: null,
    revision: null,
  });
  vi.mocked(startFirstStep).mockResolvedValue("draft");
  vi.mocked(createWorkspaceContextChat).mockResolvedValue("context-draft");
});
afterEach(() => {
  retainWorkspaceUi([]);
  closeChats([]);
  retainedWorkspaces().forEach(releaseWorkspace);
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

async function shell(
  kind: "conversation" | "new-conversation" = "conversation",
) {
  const ui = workspaceUi("garden");
  const { session } = ui;
  await session.load();
  await session.open({ kind, conversationId: "source" });
  const wrapper = mount(AppShell, {
    attachTo: document.body,
    props: {
      currentWorkspaceId: "garden",
      mobile: false,
      diagnosticsPaused: true,
    },
    global: { stubs: { ViewHost: Host, GuideOverlay: true, AppSidebar: true } },
  });
  await vi.dynamicImportSettled();
  await flushPromises();
  const host = () =>
    wrapper
      .findAllComponents(Host)
      .find(
        (view) => view.props("pane").id === session.capture().address?.paneId,
      )!;
  const entry = () => currentEntry(host().props("pane").navigation);
  const start = host().vm.start;
  const guide = () => wrapper.getComponent(GuideOverlay);
  async function advance() {
    guide().vm.$emit("advance");
    await flushPromises();
  }
  async function methodDocument() {
    await start("garden", "source", "workingMethod");
    expect(guide().props("step").id).toBe("intro");
    await advance();
    expect(guide().props("step").id).toBe("document");
    expect(entry()).toMatchObject({
      target: workspaceContextTarget,
      presentation: { workspaceDocument: "method" },
    });
  }
  return {
    wrapper,
    ui,
    session,
    host,
    entry,
    start,
    guide,
    advance,
    methodDocument,
  };
}

test("loads desktop and iOS Documents progress and allows pane focus after a load failure", async () => {
  vi.mocked(ensureFirstDayLoaded).mockRejectedValueOnce(new Error("offline"));
  const { wrapper } = await shell();
  expect(ensureFirstDayLoaded).toHaveBeenCalledWith("garden");
  expect(wrapper.vm.focusFirstSteps()).toBe(true);
  expect(document.activeElement).toBe(
    wrapper.get("[data-first-steps-heading]").element,
  );
  await wrapper.setProps({
    currentWorkspaceId: "android-documents:Garden",
    mobile: true,
  });
  await wrapper.setProps({ currentWorkspaceId: "ios:/external" });
  expect(ensureFirstDayLoaded).toHaveBeenCalledTimes(1);
  await wrapper.setProps({ currentWorkspaceId: "ios-documents:Notes/Garden" });
  expect(ensureFirstDayLoaded).toHaveBeenLastCalledWith(
    "ios-documents:Notes/Garden",
  );
});

test.each(["conversation", "new-conversation"] as const)(
  "the task guide returns to its trigger or focuses the %s composer without creating a draft",
  async (kind) => {
    const { start, guide, advance, host, wrapper } = await shell(kind);
    await start("garden", "source", "captureTask");
    const step = guide().props("step");
    expect(step.id).toBe("captureTask");
    expect(wrapper.get(step.anchors[0].selector).element).toBe(
      host().get("textarea").element,
    );
    guide().vm.$emit("close");
    await flushPromises();
    expect(document.activeElement).toBe(
      wrapper.get('[data-first-step="captureTask"]').element,
    );
    await start("garden", "source", "captureTask");
    await advance();
    expect(wrapper.findComponent(GuideOverlay).exists()).toBe(false);
    expect(host().props("focusConversation")).toBe("source");
    expect(startFirstStep).not.toHaveBeenCalled();
  },
);

test("closing either method step restores focus without starting the suggestion", async () => {
  const { wrapper, start, guide, methodDocument } = await shell();
  await start("garden", "source", "workingMethod");
  guide().vm.$emit("close");
  await flushPromises();
  expect(document.activeElement).toBe(
    wrapper.get('[data-first-step="workingMethod"]').element,
  );
  await methodDocument();
  expect(wrapper.vm.focusFirstSteps()).toBe(false);
  guide().vm.$emit("close");
  await flushPromises();
  expect(document.activeElement).toBe(
    wrapper.get("[data-working-method-document] h3").element,
  );
  expect(startFirstStep).not.toHaveBeenCalled();
});

test.each([
  ["Review weekly", "r1"],
  ["  ", undefined],
] as const)(
  "hands off working method text %j to one focused draft",
  async (text, revision) => {
    const { methodDocument, guide, entry, host, wrapper, session } =
      await shell();
    await methodDocument();
    vi.mocked(readWorkspaceDocument).mockResolvedValueOnce({
      path: ".situate/working-method.md",
      version: { text, revision: "r1" },
      html: "",
      issues: [],
    });
    guide().vm.$emit("advance");
    guide().vm.$emit("advance");
    await flushPromises();
    expect(readWorkspaceDocument).toHaveBeenCalledExactlyOnceWith(
      expect.anything(),
      ".situate/working-method.md",
    );
    expect(startFirstStep).toHaveBeenCalledExactlyOnceWith(
      "garden",
      "workingMethod",
      !!revision,
      revision,
    );
    expect(session.state.document!.layout.tabs).toHaveLength(2);
    expect(entry().target).toEqual({
      kind: "conversation",
      conversationId: "draft",
    });
    expect(host().props("focusConversation")).toBe("draft");
    expect(wrapper.findComponent(GuideOverlay).exists()).toBe(false);
  },
);

test("reports a failed document read and leaves workspace context open", async () => {
  const { methodDocument, advance, wrapper, entry } = await shell();
  await methodDocument();
  vi.mocked(readWorkspaceDocument).mockRejectedValueOnce(
    new Error("files.theFileCouldNotBeRead"),
  );
  await advance();
  expect(wrapper.findComponent(GuideOverlay).exists()).toBe(false);
  expect(wrapper.get("dialog[open]").text()).toContain(
    "⟦files.theFileCouldNotBeRead⟧",
  );
  expect(entry().target).toEqual(workspaceContextTarget);
  expect(startFirstStep).not.toHaveBeenCalled();
});

test("ends the guide if context cannot open", async () => {
  const { ui, start, advance, wrapper, entry } = await shell();
  vi.spyOn(ui.coordinator, "open").mockResolvedValueOnce(false);
  await start("garden", "source", "workingMethod");
  await advance();
  expect(wrapper.findComponent(GuideOverlay).exists()).toBe(false);
  expect(entry().target).toMatchObject({ conversationId: "source" });
  expect(startFirstStep).not.toHaveBeenCalled();
});

test("leaving the method document while it loads cancels the handoff", async () => {
  const { methodDocument, guide, session, wrapper } = await shell();
  await methodDocument();
  let finish!: () => void;
  vi.mocked(readWorkspaceDocument).mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = () => resolve(null);
      }),
  );
  guide().vm.$emit("advance");
  await nextTick();
  expect(guide().props("busy")).toBe(true);
  session.dispatch({ type: "new-tab" });
  await nextTick();
  finish();
  await flushPromises();
  expect(wrapper.findComponent(GuideOverlay).exists()).toBe(false);
  expect(startFirstStep).not.toHaveBeenCalled();
});

test("ignores suggestions from other workspaces, inactive chats and replaced entries", async () => {
  const { start, session, wrapper } = await shell();
  await start("other", "source", "notes");
  await start("garden", "other", "notes");
  await start("garden", "source", "workingMethod");
  await session.open(workspaceContextTarget);
  await start("garden", "source", "notes");
  expect(wrapper.findComponent(GuideOverlay).exists()).toBe(false);
  expect(startFirstStep).not.toHaveBeenCalled();
});

test("opens context drafts in a separate focused tab without suggestions", async () => {
  const { session, wrapper, entry, host } = await shell();
  await session.open(workspaceContextTarget);
  const create = wrapper.getComponent(Settings).props("onWorkspaceContextChat");
  const request: WorkspaceContextChat = {
    document: "about",
    expectedRevision: "v1",
  };
  await create(request);
  await flushPromises();
  expect(createWorkspaceContextChat).toHaveBeenCalledExactlyOnceWith(
    "garden",
    request,
  );
  expect(entry()).toMatchObject({
    target: { kind: "conversation", conversationId: "context-draft" },
    presentation: { suppressFirstSteps: true },
  });
  expect(host().props("focusConversation")).toBe("context-draft");
  await create(request);
  expect(createWorkspaceContextChat).toHaveBeenCalledTimes(1);
});

test("a context draft failure reaches settings without replacing the document", async () => {
  const { session, wrapper, entry } = await shell();
  await session.open(workspaceContextTarget);
  const create = wrapper.getComponent(Settings).props("onWorkspaceContextChat");
  vi.mocked(createWorkspaceContextChat).mockRejectedValueOnce(
    new Error("ai.conversationCouldNotBeCreated"),
  );
  await expect(create({ document: "method" })).rejects.toThrow(
    "ai.conversationCouldNotBeCreated",
  );
  expect(entry().target).toEqual(workspaceContextTarget);
  expect(session.state.document!.layout.tabs).toHaveLength(1);
});

test("a dismissed step cannot open an empty draft", async () => {
  const { start, session, entry } = await shell();
  vi.mocked(startFirstStep).mockResolvedValueOnce(undefined);
  await start("garden", "source", "notes");
  expect(session.state.document!.layout.tabs).toHaveLength(1);
  expect(entry().target).toMatchObject({ conversationId: "source" });
});

test("a delayed draft does not replace a newly selected view", async () => {
  const { start, session, entry } = await shell();
  let finish!: () => void;
  vi.mocked(startFirstStep).mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = () => resolve("late");
      }),
  );
  const pending = start("garden", "source", "notes");
  await session.open(workspaceContextTarget);
  finish();
  await pending;
  expect(entry().target).toEqual(workspaceContextTarget);
  expect(session.state.document!.layout.tabs).toHaveLength(1);
});

test("rejects suggestions before draft creation when all tabs are occupied", async () => {
  const { session, start } = await shell();
  for (let i = 1; i < MAX_OPEN_TABS; ++i)
    session.dispatch({
      type: "new-tab",
      target: { kind: "conversation", conversationId: "source" },
    });
  await expect(start("garden", "source", "notes")).rejects.toEqual({
    key: "layoutUi.tabLimit",
    params: { count: MAX_OPEN_TABS },
  });
  expect(startFirstStep).not.toHaveBeenCalled();
});

test("reports failed draft creation and unavailable placement to the requesting chat", async () => {
  const { session, start, entry } = await shell();
  vi.mocked(startFirstStep).mockRejectedValueOnce(new Error("offline"));
  await expect(start("garden", "source", "notes")).rejects.toThrow(
    "firstSteps.startFailed",
  );
  vi.spyOn(session, "runAction").mockResolvedValueOnce({
    status: "unavailable",
  });
  await expect(start("garden", "source", "notes")).rejects.toThrow(
    "firstSteps.startFailed",
  );
  expect(entry().target).toMatchObject({ conversationId: "source" });
});
