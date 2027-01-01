import { afterEach, expect, it, vi } from "vitest";
import { flushPromises, mount } from "@vue/test-utils";
import { invoke } from "@tauri-apps/api/core";
import { emptyRuntime } from "../ai/queue-runtime";
import { dictateDraft } from "../dictation/draft";
import {
  dictation,
  refreshDictation,
  stopDictationListeners,
} from "../dictation/runtime";
const events = vi.hoisted(
  () => new Map<string, (event: { payload: unknown }) => void>(),
);
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name, listener) => {
    events.set(name, listener);
    return () => events.delete(name);
  }),
}));
import {
  defineComponent,
  h,
  markRaw,
  onBeforeUnmount,
  onMounted,
  onUnmounted,
  type Component,
} from "vue";
import ViewHost from "./ViewHost.vue";
import {
  closeChats,
  saveChatDrafts,
  workspaceChat,
  workspaceConversations,
} from "../ai/chat";
import { workspaceUi, retainWorkspaceUi, type WorkspaceUi } from "./runtime";
import { emptyLayout, reduceLayout, type Pane, type TopicTab } from "./model";
import { acceptRecoveryState } from "../recovery";

const diagnostics = vi.hoisted(() => ({ emit: vi.fn(), resolve: vi.fn() }));
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  invoke: vi.fn(),
}));
vi.mock("../diagnostics", () => ({
  diagnosticsFor: diagnostics.resolve,
}));
afterEach(() => {
  stopDictationListeners();
  vi.clearAllMocks();
  retainWorkspaceUi([]);
  closeChats([]);
});
function conversationDefinition(component: Component) {
  return {
    ...workspaceUi("workspace").registry.definitions.get("conversation")!,
    component,
  };
}

it.each([
  ["⟦recovery.manage⟧", undefined],
  ["⟦pluginManagement.inspect⟧", "reading"],
] as const)(
  "opens %s from a suspended plugin in the same pane",
  async (label, contentId) => {
    const pane: Pane = {
      id: "pane",
      navigation: {
        cursor: 0,
        entries: [
          {
            id: "entry",
            target: { kind: "view", viewId: "reading:list" },
            presentation: null,
          },
        ],
      },
    };
    const tab = { id: "tab" } as TopicTab;
    const open = vi.fn(async () => true);
    acceptRecoveryState({ revision: 0, recovery: true, resumed: [] });
    const wrapper = mount(ViewHost, {
      props: {
        ui: {
          session: {
            workspaceId: "workspace",
            capture: (address: unknown) => ({ address }),
            state: { document: null },
          },
          registry: { definitions: new Map(), browsableViews: [] },
          coordinator: { open },
          plugins: Promise.resolve({
            state: { plugins: [{ id: "reading", enabled: true }] },
          }),
        } as unknown as WorkspaceUi,
        pane,
        tab,
        workspaceName: "Workspace",
      },
    });
    try {
      await flushPromises();
      const action = wrapper
        .findAll("button")
        .find((button) => button.text() === label);
      expect(action).toBeDefined();
      await action!.trigger("click");
      expect(open).toHaveBeenCalledWith(
        {
          kind: "view",
          viewId: "plugins",
          ...(contentId ? { contentId } : {}),
        },
        expect.objectContaining({
          address: { tabId: tab.id, paneId: pane.id },
        }),
        undefined,
        undefined,
      );
    } finally {
      wrapper.unmount();
      acceptRecoveryState({ revision: 0, recovery: false, resumed: [] });
    }
  },
);

it("renders temporary chats with conversation props and preserves the mounted pane on promotion", async () => {
  const mounted = vi.fn();
  const unmounted = vi.fn();
  const component = markRaw(
    defineComponent({
      props: [
        "workspaceScope",
        "conversationId",
        "presentation",
        "navigationId",
        "navigationOpen",
      ],
      setup(props) {
        onMounted(mounted);
        onUnmounted(unmounted);
        return () => h("div", props.conversationId);
      },
    }),
  );
  const pane: Pane = {
    id: "pane",
    navigation: {
      cursor: 0,
      entries: [
        {
          id: "entry",
          target: { kind: "new-conversation", conversationId: "same-id" },
          presentation: { scrollTop: 24 },
        },
      ],
    },
  };
  const ui = {
    session: {
      workspaceId: "workspace",
      capture: () => ({}),
      state: { document: null },
    },
    registry: {
      definitions: new Map([
        ["conversation", conversationDefinition(component)],
      ]),
    },
  } as unknown as WorkspaceUi;
  const wrapper = mount(ViewHost, {
    props: {
      ui,
      pane,
      tab: { id: "tab" } as TopicTab,
      workspaceName: "Workspace",
    },
  });
  try {
    await flushPromises();
    expect(wrapper.findComponent(component).props()).toEqual({
      workspaceScope: "workspace",
      conversationId: "same-id",
      presentation: { scrollTop: 24 },
      navigationId: "",
      navigationOpen: false,
    });
    workspaceConversations("workspace").state.conversations = [
      { id: "same-id", title: "Garden", revision: 1 },
    ];
    await wrapper.setProps({
      pane: {
        ...pane,
        navigation: {
          ...pane.navigation,
          entries: [
            {
              ...pane.navigation.entries[0]!,
              target: { kind: "conversation", conversationId: "same-id" },
            },
          ],
        },
      },
    });
    expect(mounted).toHaveBeenCalledTimes(1);
    expect(unmounted).not.toHaveBeenCalled();
    expect(wrapper.findComponent(component).props("conversationId")).toBe(
      "same-id",
    );
  } finally {
    wrapper.unmount();
  }
});

it("waits for the dictation result even when the native owner has just finished", async () => {
  vi.mocked(invoke).mockImplementation(async (command) => {
    if (command === "dictation_snapshot")
      return { supported: true, model: "ready", busy: false, owner: null };
  });
  const inventory = workspaceConversations("workspace");
  const chat = workspaceChat("workspace", "garden");
  await dictateDraft(
    "workspace",
    "garden",
    chat.state,
    () => true,
    async () => {},
  );
  const id = dictation.owner!.id;
  await refreshDictation();
  expect(dictation.owner).toBeNull();
  const recovery = inventory.recoverMissingDraft("garden", () => true);
  await flushPromises();
  events.get("dictation-result")!({
    payload: { id, text: "Plant the seeds." },
  });
  const draft = await recovery;
  expect(draft).toBeTruthy();
  expect(workspaceChat("workspace", draft).state.draft).toBe(
    "Plant the seeds.",
  );
});

it.each(["collapsed archive", "failed archive"])(
  "recovers input after sync deletes a chat with a %s",
  async (scenario) => {
    const archived = scenario === "collapsed archive";
    const target = { kind: "conversation", conversationId: "garden" } as const;
    const layout = reduceLayout(emptyLayout(), { type: "open", target }, () =>
      crypto.randomUUID(),
    );
    let deleted = false;
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === "layout_load")
        return {
          revision: "stored",
          data: { version: 1, pinnedViews: [], layout },
        };
      if (command === "ai_conversation_archive") throw "Archive failed";
      if (command === "ai_conversations")
        return !deleted &&
          !!(args as { archived?: boolean }).archived === archived
          ? [{ id: "garden", title: "Garden", revision: 1, archived }]
          : [];
      if (command === "ai_conversation_title") return deleted ? null : "Garden";
      if (command === "ai_create_conversation") {
        const { id, title, initial } = args as {
          id: string;
          title: string;
          initial: { draft: string };
        };
        return {
          id,
          title,
          version: 2,
          revision: 0,
          draft: initial.draft,
          messages: [],
          runtime: emptyRuntime(),
        };
      }
      throw new Error(`Unexpected command: ${command}`);
    });
    const inventory = workspaceConversations("workspace");
    await inventory.refresh();
    await inventory.setArchiveOpen(true);
    const ui = workspaceUi("workspace");
    await ui.session.load();
    expect(inventory.state.conversations[0]?.archived).toBe(archived);
    await inventory.setArchiveOpen(false);
    if (!archived) {
      await expect(inventory.setArchived("garden", true)).rejects.toBe(
        "Archive failed",
      );
      await inventory.refresh();
      await flushPromises();
      expect(inventory.archiveRetries.get("garden")).toBe(true);
    }
    workspaceChat("workspace", "garden").state.draft = "Before autosave";
    deleted = true;
    await inventory.refresh();
    await flushPromises();
    const navigation =
      ui.session.state.document!.layout.tabs[0]!.panes[0]!.navigation;
    const next = navigation.entries[navigation.cursor]!.target;
    if (next.kind !== "conversation" && next.kind !== "new-conversation")
      throw new Error("Missing editor");
    expect(next.conversationId).not.toBe("garden");
    expect(workspaceChat("workspace", next.conversationId).state.draft).toBe(
      "Before autosave",
    );
    expect(inventory.archiveRetries.size).toBe(0);
    await expect(saveChatDrafts("workspace")).resolves.toBeUndefined();
  },
);

it("recovers input after the originating tab has closed", async () => {
  vi.mocked(invoke).mockImplementation(async (command, args) => {
    if (command === "layout_load") return { revision: null, data: null };
    if (command === "ai_conversation_title") return null;
    if (command === "ai_create_conversation") {
      const { id, title, initial } = args as {
        id: string;
        title: string;
        initial: { draft: string };
      };
      return {
        id,
        title,
        version: 2,
        revision: 0,
        draft: initial.draft,
        messages: [],
        runtime: emptyRuntime(),
      };
    }
    throw new Error(`Unexpected command: ${command}`);
  });
  const inventory = workspaceConversations("workspace").state;
  inventory.conversations = [{ id: "garden", title: "Garden", revision: 1 }];
  inventory.loaded = true;
  const ui = workspaceUi("workspace");
  await ui.session.load();
  const chat = workspaceChat("workspace", "garden");
  chat.state.draft = "Notes from a closed tab";
  inventory.conversations = [];
  await flushPromises();
  expect(inventory.conversations).toHaveLength(1);
  const next = inventory.conversations[0]!.id;
  expect(next).not.toBe("garden");
  expect(invoke).toHaveBeenCalledWith(
    "ai_create_conversation",
    expect.objectContaining({
      id: next,
      initial: expect.objectContaining({ recoveredDraft: true }),
    }),
  );
  expect(workspaceChat("workspace", next).state.draft).toBe(
    "Notes from a closed tab",
  );
  await expect(saveChatDrafts("workspace")).resolves.toBeUndefined();
  inventory.conversations = [];
  await flushPromises();
  expect(inventory.conversations).toEqual([]);
  expect(
    vi
      .mocked(invoke)
      .mock.calls.filter(([name]) => name === "ai_create_conversation"),
  ).toHaveLength(1);
});

it("opens a failed recovery when no navigation entry remains", async () => {
  diagnostics.resolve.mockReturnValue({ emit: diagnostics.emit });
  vi.mocked(invoke).mockImplementation(async (command) => {
    if (command === "layout_load") return { revision: null, data: null };
    if (command === "ai_conversation_title") return null;
    if (command === "ai_create_conversation")
      throw "native.ai.conversation.tooLargeToSave";
    throw new Error(`Unexpected command: ${command}`);
  });
  const inventory = workspaceConversations("workspace").state;
  inventory.conversations = [{ id: "garden", title: "Garden", revision: 1 }];
  inventory.loaded = true;
  const ui = workspaceUi("workspace");
  await ui.session.load();
  const chat = workspaceChat("workspace", "garden");
  chat.state.draft = "Needs editing";
  inventory.conversations = [];
  await flushPromises();
  const navigation =
    ui.session.state.document!.layout.tabs[0]!.panes[0]!.navigation;
  const next = navigation.entries[navigation.cursor]!.target;
  if (next.kind !== "new-conversation")
    throw new Error("Missing recovery editor");
  expect(workspaceChat("workspace", next.conversationId).state).toMatchObject({
    unsaved: true,
    draft: "Needs editing",
  });
});

it("keeps recovered input in the same pane and blocks close when saving fails", async () => {
  const target = { kind: "conversation", conversationId: "garden" } as const;
  const layout = reduceLayout(emptyLayout(), { type: "open", target }, () =>
    crypto.randomUUID(),
  );
  vi.mocked(invoke).mockImplementation(async (command) => {
    if (command === "layout_load")
      return {
        revision: "retained",
        data: { version: 1, pinnedViews: [], layout },
      };
    if (command === "ai_conversation_title") return null;
    throw new Error(`Unexpected command: ${command}`);
  });
  const inventory = workspaceConversations("workspace").state;
  inventory.conversations = [{ id: "garden", title: "Garden", revision: 1 }];
  inventory.loaded = true;
  const ui = workspaceUi("workspace");
  await ui.session.load();
  const chat = workspaceChat("workspace", "garden");
  const files = [
    { id: "picture", mimeType: "image/gif", size: 20, name: "picture.gif" },
  ];
  const references = [
    {
      kind: "live",
      workspaceId: "workspace",
      path: "garden.md",
      anchorRevision: "a".repeat(40),
    },
  ] as const;
  chat.state.draft = "Keep this";
  chat.state.draftAttachments = files;
  chat.state.draftReferences = [...references];
  inventory.conversations = [];
  await flushPromises();
  const navigation =
    ui.session.state.document!.layout.tabs[0]!.panes[0]!.navigation;
  const next = navigation.entries[navigation.cursor]!.target;
  if (next.kind !== "new-conversation")
    throw new Error("Missing replacement draft");
  expect(next.conversationId).not.toBe("garden");
  expect(workspaceChat("workspace", next.conversationId).state).toMatchObject({
    ephemeral: true,
    draft: "Keep this",
    draftAttachments: files,
    draftReferences: references,
  });
  await expect(saveChatDrafts("workspace")).rejects.toThrow(
    "ai.saveTheConversationBeforeClosing",
  );
  expect(vi.mocked(invoke)).toHaveBeenCalledWith(
    "ai_create_conversation",
    expect.objectContaining({
      id: next.conversationId,
      initial: expect.objectContaining({
        draft: "Keep this",
        attachments: files,
        references,
      }),
    }),
  );
  expect(
    vi
      .mocked(invoke)
      .mock.calls.some(([name]) => name === "ai_conversation_action"),
  ).toBe(false);
});

it("waits for a retained chat lookup, retries a read failure, and never opens a missing chat", async () => {
  const mounted = vi.fn();
  const component = markRaw(
    defineComponent({
      setup() {
        onMounted(mounted);
        return () => h("div", "Conversation");
      },
    }),
  );
  const pane: Pane = {
    id: "pane",
    navigation: {
      cursor: 0,
      entries: [
        {
          id: "entry",
          target: { kind: "conversation", conversationId: "deleted" },
          presentation: null,
        },
      ],
    },
  };
  const lookup = vi
    .fn()
    .mockRejectedValueOnce("native.ai.storage.failed")
    .mockResolvedValueOnce(null);
  const layout = reduceLayout(
    emptyLayout(),
    { type: "open", target: pane.navigation.entries[0]!.target },
    () => crypto.randomUUID(),
  );
  vi.mocked(invoke).mockImplementation(async (command, args) => {
    if (command === "layout_load")
      return {
        revision: "retained",
        data: { version: 1, pinnedViews: [], layout },
      };
    if (command === "ai_conversation_title") return lookup(args);
    throw new Error(`Unexpected command: ${command}`);
  });
  const active = workspaceUi("workspace");
  await active.session.load();
  const ui = {
    ...active,
    registry: {
      ...active.registry,
      definitions: new Map([
        ["conversation", conversationDefinition(component)],
      ]),
    },
  };
  const wrapper = mount(ViewHost, {
    props: {
      ui,
      pane,
      tab: { id: "tab" } as TopicTab,
      workspaceName: "Workspace",
    },
  });
  try {
    await flushPromises();
    expect(
      wrapper.getComponent({ name: "SituateLoading" }).props(),
    ).toMatchObject({
      pending: true,
      label: "⟦layoutHost.openingConversation⟧",
    });
    expect(mounted).not.toHaveBeenCalled();
    const inventory = workspaceConversations("workspace").state;
    inventory.loaded = true;
    await flushPromises();
    const retry = wrapper.get("button");
    expect(retry.text()).toBe("⟦layoutHost.retry⟧");
    await retry.trigger("click");
    await flushPromises();
    expect(lookup).toHaveBeenCalledTimes(2);
    expect(wrapper.get(".view-chooser").text()).toContain(
      "⟦layoutHost.chooserTitle⟧",
    );
    expect(mounted).not.toHaveBeenCalled();
    await expect(saveChatDrafts("workspace")).resolves.toBeUndefined();
  } finally {
    wrapper.unmount();
  }
});
it("shows the new-tab chooser for an unavailable conversation target", async () => {
  const component = markRaw(
    defineComponent({ render: () => h("div", "Conversation content") }),
  );
  const pane: Pane = {
    id: "pane",
    navigation: {
      cursor: 0,
      entries: [
        {
          id: "entry",
          target: { kind: "conversation", conversationId: "garden" },
          presentation: null,
        },
      ],
    },
  };
  const inventory = workspaceConversations("workspace").state;
  inventory.conversations = [{ id: "garden", title: "Garden", revision: 1 }];
  inventory.loaded = true;
  const ui = {
    session: {
      workspaceId: "workspace",
      capture: () => ({}),
      state: { document: null },
    },
    registry: {
      definitions: new Map([
        ["conversation", conversationDefinition(component)],
      ]),
    },
  } as unknown as WorkspaceUi;
  const wrapper = mount(ViewHost, {
    props: {
      ui,
      pane,
      tab: { id: "tab" } as TopicTab,
      workspaceName: "Workspace",
    },
  });
  try {
    await flushPromises();
    expect(wrapper.findComponent(component).exists()).toBe(true);
    inventory.deletedConversationIds.add("garden");
    await flushPromises();
    expect(wrapper.findComponent(component).exists()).toBe(false);
    expect(wrapper.get(".view-chooser").text()).toContain(
      "⟦layoutHost.chooserTitle⟧",
    );
    await wrapper.get(".new-conversation").trigger("click");
    expect(wrapper.emitted("newConversation")).toHaveLength(1);
    const chooser = wrapper.get(".view-chooser").html();
    await wrapper.setProps({
      pane: {
        ...pane,
        navigation: {
          cursor: 0,
          entries: [
            { id: "empty", target: { kind: "empty" }, presentation: null },
          ],
        },
      },
    });
    expect(wrapper.get(".view-chooser").html()).toBe(chooser);
  } finally {
    wrapper.unmount();
  }
});
it("retains an unmounting view's presentation on its own history entry", async () => {
  const dispatch = vi.fn();
  const component = markRaw(
    defineComponent({
      emits: ["presentation"],
      setup(_, { emit }) {
        onBeforeUnmount(() => emit("presentation", { scrollTop: 25 }));
        return () => h("div", "File");
      },
    }),
  );
  const pane: Pane = {
    id: "pane",
    navigation: {
      cursor: 0,
      entries: [
        {
          id: "first",
          target: { kind: "view", viewId: "files", contentId: "first.md" },
          presentation: null,
        },
        {
          id: "second",
          target: { kind: "view", viewId: "files", contentId: "second.md" },
          presentation: null,
        },
      ],
    },
  };
  const ui = {
    session: {
      workspaceId: "workspace",
      capture: () => ({}),
      current: () => true,
      dispatch,
      state: { document: null },
    },
    registry: { definitions: new Map([["files", { id: "files", component }]]) },
  } as unknown as WorkspaceUi;
  const wrapper = mount(ViewHost, {
    props: {
      ui,
      pane,
      tab: { id: "tab" } as TopicTab,
      workspaceName: "Workspace",
    },
  });
  await flushPromises();
  await wrapper.setProps({
    pane: { ...pane, navigation: { ...pane.navigation, cursor: 1 } },
  });
  await flushPromises();
  expect(dispatch).toHaveBeenCalledWith({
    type: "retain-presentation",
    tabId: "tab",
    paneId: "pane",
    entryId: "first",
    presentation: { scrollTop: 25 },
  });
  wrapper.unmount();
});

it("logs a consumed view failure in its workspace and retains the fallback", async () => {
  diagnostics.resolve.mockReturnValue({ emit: diagnostics.emit });
  const pane: Pane = {
    id: "pane",
    navigation: {
      cursor: 0,
      entries: [
        {
          id: "entry",
          target: { kind: "view", viewId: "broken" },
          presentation: null,
        },
      ],
    },
  };
  const ui = {
    session: {
      workspaceId: "PRIVATE_SCOPE",
      capture: () => ({}),
      state: { document: null },
    },
    registry: {
      definitions: new Map([
        [
          "broken",
          {
            id: "broken",
            component: defineComponent({
              setup() {
                const fail = (): never => {
                  throw new Error("PRIVATE_SENTINEL");
                };
                return () => fail();
              },
            }),
          },
        ],
      ]),
    },
  } as unknown as WorkspaceUi;
  const globalHandler = vi.fn();
  const wrapper = mount(ViewHost, {
    props: {
      ui,
      pane,
      tab: { id: "tab" } as TopicTab,
      workspaceName: "PRIVATE_SENTINEL",
    },
    global: { config: { errorHandler: globalHandler } },
  });
  try {
    await flushPromises();
    expect(wrapper.find('[role="status"]').exists()).toBe(true);
    expect(wrapper.text()).toContain("layoutHost.viewFailed");
    expect(globalHandler).not.toHaveBeenCalled();
    expect(diagnostics.resolve).toHaveBeenCalledWith("PRIVATE_SCOPE");
    expect(diagnostics.emit).toHaveBeenCalledExactlyOnceWith(
      "runtime.failed",
      "ui",
      { boundary: "view", error_code: "unknown", error_type: "error" },
      undefined,
      "error",
    );
    expect(JSON.stringify(diagnostics.emit.mock.calls)).not.toContain(
      "PRIVATE_SENTINEL",
    );
  } finally {
    wrapper.unmount();
  }
});
