import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { initializeRecovery } from "../recovery";
import { flushPromises, mount } from "@vue/test-utils";
import {
  defineAsyncComponent,
  defineComponent,
  h,
  nextTick,
  onUnmounted,
  type Component,
  watch,
} from "vue";
import { createLayoutSession } from "./session";
import { createWorkspaceShortcuts } from "./workspace-shortcuts";
import {
  createUiCoordinator,
  createViewRegistry,
  resolveViewTarget,
  type ViewAvailability,
  type ViewDefinition,
} from "./registry";
import { emptyLayout, selectedTab } from "./model";
import { currentEntry } from "./navigation";
import { MAX_OPEN_TABS, MAX_PANES_PER_TAB } from "./limits";
import { confirmation, dictation } from "../dictation/runtime";
import ViewHost from "./ViewHost.vue";

beforeAll(initializeRecovery);

const cleanup: (() => void)[] = [];
afterEach(() => {
  cleanup
    .splice(0)
    .reverse()
    .forEach((dispose) => dispose());
});
function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}
function definition(
  id: string,
  reveal?: ViewDefinition["reveal"],
): ViewDefinition {
  return {
    id,
    title: () => id,
    icon: "folder",
    component: defineComponent(() => () => h("p", id)),
    reveal,
  };
}
async function setup() {
  let id = 0;
  const session = createLayoutSession(
    "workspace",
    {
      load: async () => ({
        revision: "1",
        data: { version: 1, layout: emptyLayout(), pinnedViews: [] },
      }),
      save: async (_workspace, _revision, data) => ({ revision: "2", data }),
    },
    () => `id-${++id}`,
  );
  cleanup.push(() => session.dispose());
  const registry = createViewRegistry();
  registry.register(definition("files"));
  registry.register(definition("conversation"));
  const coordinator = createUiCoordinator(session, registry);
  await session.load();
  return {
    session,
    registry,
    coordinator,
    titleFor: () => "Test",
    plugins: undefined,
    themes: [],
    shortcuts: createWorkspaceShortcuts(session.workspaceId),
    dispose: () => {},
  };
}
function entry(ui: Awaited<ReturnType<typeof setup>>) {
  const tab = selectedTab(ui.session.state.document!.layout)!;
  return currentEntry(
    tab.panes.find((pane) => pane.id === tab.activePaneId)!.navigation,
  );
}

describe("agent chat placement", () => {
  it("opens beside the specified pane of an inactive tab and reports the geometry and calling chat locations", async () => {
    const { coordinator, session } = await setup();
    const { tabId, paneId } = session.capture().address!;
    const origin = { kind: "conversation", conversationId: "origin" } as const;
    await coordinator.open(origin);
    session.dispatch({ type: "new-tab", target: origin });
    const second = session.capture().address!;
    await coordinator.open({ kind: "view", viewId: "files" });

    const opened = await coordinator.placeChat(
      "new-chat",
      { kind: "new_pane", tabId, anchorPaneId: paneId, edge: "left" },
      {},
    );
    const newPane = session.capture().address!;
    expect(newPane.tabId).toBe(tabId);
    expect(newPane.paneId).not.toBe(paneId);
    expect(opened).toEqual({ status: "opened", destination: newPane });
    const layout = coordinator.inspectLayout({}, "origin")!;
    expect(layout.activeTabId).toBe(tabId);
    expect(layout.conversationPanes).toEqual([{ tabId, paneId }]);
    expect(layout.tabs[0]!.panes).toMatchObject([
      {
        id: newPane.paneId,
        kind: "conversation",
        bounds: { left: 0, top: 0, right: 0.5, bottom: 1 },
        canGoBack: false,
      },
      {
        id: paneId,
        kind: "conversation",
        bounds: { left: 0.5, top: 0, right: 1, bottom: 1 },
      },
    ]);
    expect(layout.tabs[1]!.panes).toMatchObject([
      { id: second.paneId, kind: "view", canGoBack: true },
    ]);
    expect(
      coordinator.inspectLayout({}, "new-chat")?.conversationPanes,
    ).toEqual([newPane]);
  });

  it("honors the explicit pane even if the same chat is visible elsewhere, with Back restoring the old view", async () => {
    const ui = await setup();
    const { coordinator, session } = ui;
    const original = session.capture().address!;
    const target = { kind: "view", viewId: "files" } as const;
    await coordinator.open(target);
    const result = await coordinator.placeChat(
      "new-chat",
      { kind: "new_tab" },
      {},
    );
    const newTab = session.capture().address!;
    expect(newTab.tabId).not.toBe(original.tabId);
    expect(result).toEqual({ status: "opened", destination: newTab });
    await expect(
      coordinator.placeChat(
        "new-chat",
        { kind: "existing_pane", ...original },
        {},
      ),
    ).resolves.toEqual({ status: "opened", destination: original });
    expect(
      coordinator.inspectLayout({}, "new-chat")?.conversationPanes,
    ).toEqual([original, newTab]);
    session.dispatch({ type: "history", ...original, delta: -1 });
    expect(entry(ui).target).toEqual(target);
    await expect(
      coordinator.placeChat("replacement", { kind: "current_pane" }, {}),
    ).resolves.toEqual({ status: "opened", destination: original });
    expect(
      coordinator.inspectLayout({}, "new-chat")?.conversationPanes,
    ).toEqual([newTab]);
  });

  it.each(["pane_limit", "tab_limit", "target_unavailable"] as const)(
    "leaves the layout untouched on %s",
    async (status) => {
      const { coordinator, session } = await setup();
      const address = session.capture().address!;
      if (status === "pane_limit") {
        for (let i = 1; i < MAX_PANES_PER_TAB; i++)
          session.dispatch({ type: "split", ...address, edge: "right" });
      } else if (status === "tab_limit") {
        for (let i = 1; i < MAX_OPEN_TABS; i++)
          session.dispatch({ type: "new-tab" });
      }
      const before = session.state.document!.layout;
      await expect(
        coordinator.placeChat(
          "retained-chat",
          status === "tab_limit"
            ? { kind: "new_tab" }
            : {
                kind: "new_pane",
                edge: "right",
                ...(status === "target_unavailable"
                  ? { tabId: "closed-tab" }
                  : {}),
              },
          {},
        ),
      ).resolves.toEqual({ status });
      expect(session.state.document!.layout).toBe(before);
      expect(coordinator.placementError).toBe(status);
    },
  );

  it("places a new chat in another pane without interrupting dictation", async () => {
    const { coordinator, session } = await setup();
    await coordinator.open({ kind: "conversation", conversationId: "origin" });
    dictation.owner = {
      id: "recording",
      scope: session.workspaceId,
      conversation: "origin",
      phase: "recording",
    };
    cleanup.push(() => {
      confirmation.value?.decide(false);
      dictation.owner = null;
    });
    const before = dictation.owner;
    await expect(
      coordinator.placeChat(
        "new-chat",
        { kind: "new_pane", edge: "right" },
        {},
      ),
    ).resolves.toMatchObject({ status: "opened" });
    expect(
      session.state.document!.layout.tabs[0]!.panes.map(
        ({ navigation }) => currentEntry(navigation).target,
      ),
    ).toEqual([
      { kind: "conversation", conversationId: "origin" },
      { kind: "conversation", conversationId: "new-chat" },
    ]);
    expect(confirmation.value).toBeNull();
    expect(dictation.owner).toBe(before);
  });
});

describe("agent layout actions", () => {
  it("describes the open layout and closes an explicit tab without guessing or falling back to the active tab", async () => {
    const { session, coordinator } = await setup();
    const first = coordinator.inspectLayout()!.tabs[0]!;
    session.dispatch({ type: "new-tab" });
    const active = coordinator.inspectLayout()!.activeTabId;
    await expect(
      coordinator.changeLayout(
        { action: "rename_tab", tabId: first.id, name: "Research" },
        {},
      ),
    ).resolves.toBe("applied");
    expect(coordinator.inspectLayout()!.tabs[0]?.title).toBe("Research");
    await expect(
      coordinator.changeLayout(
        { action: "close_tab", tabId: "no-longer-open" },
        {},
      ),
    ).resolves.toBe("unavailable");
    expect(coordinator.inspectLayout()!.tabs).toHaveLength(2);
    await expect(
      coordinator.changeLayout({ action: "close_tab", tabId: first.id }, {}),
    ).resolves.toBe("applied");
    expect(coordinator.inspectLayout()!.tabs.map(({ id }) => id)).toEqual([
      active,
    ]);
    expect(session.state.document?.layout.closedTabs[0]?.tab.name).toBe(
      "Research",
    );
  });

  it("maximizes idempotently, keeps history local and does not close the last pane's tab", async () => {
    const { session, coordinator } = await setup();
    const { id: tabId, activePaneId: paneId } =
      coordinator.inspectLayout()!.tabs[0]!;
    await coordinator.open({ kind: "view", viewId: "files" });
    session.dispatch({ type: "split", tabId, paneId, edge: "right" });
    const toggle = {
      action: "set_pane_maximized",
      tabId,
      paneId,
      maximized: true,
    } as const;
    await expect(coordinator.changeLayout(toggle, {})).resolves.toBe("applied");
    await expect(coordinator.changeLayout(toggle, {})).resolves.toBe(
      "unchanged",
    );
    expect(coordinator.inspectLayout()!.tabs[0]?.maximizedPaneId).toBe(paneId);
    await expect(
      coordinator.changeLayout({ ...toggle, maximized: false }, {}),
    ).resolves.toBe("applied");
    await expect(
      coordinator.changeLayout(
        { action: "pane_history", tabId, paneId, direction: "back" },
        {},
      ),
    ).resolves.toBe("applied");
    const other = coordinator
      .inspectLayout()!
      .tabs[0]!.panes.find(({ id }) => id !== paneId)!;
    expect(other.canGoForward).toBe(false);
    await coordinator.changeLayout(
      { action: "close_pane", tabId, paneId: other.id },
      {},
    );
    await coordinator.changeLayout({ action: "close_pane", tabId, paneId }, {});
    expect(coordinator.inspectLayout()!.tabs).toEqual([
      expect.objectContaining({
        id: tabId,
        panes: [expect.objectContaining({ canGoBack: false })],
      }),
    ]);
  });
});

describe("registered workspace navigation", () => {
  it("resolves registered views and treats missing registrations as absent targets", () => {
    const registry = createViewRegistry();
    registry.register(definition("files"));
    expect(resolveViewTarget({ kind: "empty" }, registry)).toEqual({
      status: "ready",
    });
    expect(
      resolveViewTarget({ kind: "view", viewId: "files" }, registry),
    ).toEqual({ status: "ready" });
    expect(
      resolveViewTarget({ kind: "view", viewId: "missing:board" }, registry),
    ).toEqual({ status: "missing" });
  });

  it("keeps installed plugin owners unavailable while a registration is absent", () => {
    const registry = createViewRegistry();
    const target = { kind: "view", viewId: "demo:board" } as const;
    expect(resolveViewTarget(target, registry, [{ id: "demo" }])).toEqual({
      status: "unavailable",
    });
    expect(resolveViewTarget(target, registry, [{ id: "other" }])).toEqual({
      status: "missing",
    });
    registry.register(definition("demo:board"));
    expect(resolveViewTarget(target, registry, [{ id: "demo" }])).toEqual({
      status: "ready",
    });
  });

  it("respects content availability without treating loading or access failures as missing", () => {
    const registry = createViewRegistry();
    let availability: ViewAvailability = { status: "loading" };
    const check = vi.fn(() => availability);
    registry.register({ ...definition("files"), availability: check });
    const target = {
      kind: "view",
      viewId: "files",
      contentId: "notes.md",
    } as const;
    expect(resolveViewTarget(target, registry)).toEqual({ status: "loading" });
    availability = { status: "missing" };
    expect(resolveViewTarget(target, registry)).toEqual({ status: "missing" });
    const retry = vi.fn(async () => {});
    availability = {
      status: "error",
      error: "native.files.accessDenied",
      retry,
    };
    expect(resolveViewTarget(target, registry)).toEqual({
      status: "error",
      error: "native.files.accessDenied",
      retry,
    });
    expect(retry).not.toHaveBeenCalled();
    expect(check).toHaveBeenLastCalledWith(target);
  });

  it("keeps availability resolver failures visible instead of replacing them with an empty view", () => {
    const registry = createViewRegistry();
    const error = new Error("Access unavailable");
    registry.register({
      ...definition("files"),
      availability() {
        throw error;
      },
    });
    expect(
      resolveViewTarget({ kind: "view", viewId: "files" }, registry),
    ).toEqual({ status: "error", error });
  });
  it("publishes complete plugin view batches and preserves the old batch on validation failure", () => {
    const registry = createViewRegistry();
    registry.register(definition("files"));
    registry.registerPlugin({
      pluginId: "a",
      enabled: true,
      views: [definition("a:old")],
    });
    registry.registerPlugin({
      pluginId: "b",
      enabled: true,
      views: [definition("b:old")],
    });
    const observed: string[][] = [];
    const stop = watch(
      () => [...registry.definitions.keys()],
      (ids) => observed.push(ids),
      { flush: "sync" },
    );
    cleanup.push(stop);
    registry.replacePlugins(new Set(["a", "b"]), [
      { pluginId: "a", enabled: true, views: [definition("a:new")] },
      { pluginId: "b", enabled: true, views: [definition("b:new")] },
    ]);
    expect(observed).toEqual([["files", "a:new", "b:new"]]);
    expect(() =>
      registry.replacePlugins(new Set(["a", "b"]), [
        { pluginId: "a", enabled: true, views: [definition("a:replacement")] },
        { pluginId: "b", enabled: true, views: [definition("files")] },
      ]),
    ).toThrow("layoutHost.duplicateView");
    expect([...registry.definitions.keys()]).toEqual([
      "files",
      "a:new",
      "b:new",
    ]);
    expect(observed).toHaveLength(1);
  });

  it("retains initial view state before mounting a newly opened target", async () => {
    const ui = await setup();
    await ui.coordinator.open(
      { kind: "view", viewId: "files", contentId: "new.md" },
      undefined,
      undefined,
      { mode: "source" },
    );
    expect(entry(ui).presentation).toEqual({ mode: "source" });
    expect(entry(ui).target).toEqual({
      kind: "view",
      viewId: "files",
      contentId: "new.md",
    });
  });
  it("applies explicit initial presentation when generic Files opening restores a file", async () => {
    const ui = await setup();
    await ui.coordinator.open({
      kind: "view",
      viewId: "files",
      contentId: "notes.md",
    });
    await ui.coordinator.open({ kind: "empty" });
    await ui.coordinator.open(
      { kind: "view", viewId: "files" },
      undefined,
      undefined,
      { mode: "source" },
    );
    expect(entry(ui).target).toEqual({
      kind: "view",
      viewId: "files",
      contentId: "notes.md",
    });
    expect(entry(ui).presentation).toEqual({ mode: "source" });
  });
  it("shows loading until a registered asynchronous view is ready", async () => {
    const ui = await setup();
    const ready = deferred<Component>();
    ui.registry.register({
      ...definition("slow"),
      component: defineAsyncComponent(() => ready.promise),
    });
    await ui.coordinator.open({ kind: "view", viewId: "slow" });
    const tab = selectedTab(ui.session.state.document!.layout)!;
    const host = mount(ViewHost, {
      props: { ui, tab, pane: tab.panes[0]!, workspaceName: "Workspace" },
    });
    cleanup.push(() => host.unmount());
    await nextTick();
    expect(host.getComponent({ name: "SituateLoading" }).props()).toMatchObject(
      {
        pending: true,
        label: "⟦layoutHost.openingView⟧",
      },
    );
    ready.resolve(defineComponent(() => () => h("p", "Loaded content")));
    await flushPromises();
    expect(host.text()).toBe("Loaded content");
  });
  it("keeps a failed view target in history and offers a retry", async () => {
    const ui = await setup();
    ui.registry.register({
      ...definition("broken"),
      component: defineComponent({
        setup() {
          throw new Error("load failed");
        },
      }),
    });
    await ui.coordinator.open({ kind: "view", viewId: "broken" });
    const tab = selectedTab(ui.session.state.document!.layout)!;
    const host = mount(ViewHost, {
      props: { ui, tab, pane: tab.panes[0]!, workspaceName: "Workspace" },
    });
    cleanup.push(() => host.unmount());
    await nextTick();
    expect(host.text()).toContain("layoutHost.viewFailed");
    expect(host.text()).toContain("layoutHost.retry");
    expect(entry(ui).target).toEqual({ kind: "view", viewId: "broken" });
  });
  it("uses one focused-pane history for built-in and plugin views without extra tabs or splits", async () => {
    const ui = await setup();
    ui.registry.registerPlugin({
      pluginId: "demo",
      enabled: true,
      views: [definition("demo:notes")],
    });
    const destination = ui.session.capture().address!;
    await ui.coordinator.open({
      kind: "view",
      viewId: "files",
      contentId: "notes.md",
    });
    await ui.coordinator.open({
      kind: "view",
      viewId: "demo:notes",
      contentId: "note-1",
    });
    const tab = selectedTab(ui.session.state.document!.layout)!;
    expect(ui.session.state.document!.layout.tabs).toHaveLength(1);
    expect(tab.panes).toHaveLength(1);
    expect(tab.activePaneId).toBe(destination.paneId);
    expect(
      tab.panes[0]!.navigation.entries.map((entry) => entry.target),
    ).toEqual([
      { kind: "empty" },
      { kind: "view", viewId: "files", contentId: "notes.md" },
      { kind: "view", viewId: "demo:notes", contentId: "note-1" },
    ]);
    ui.coordinator.dispatch({ type: "history", ...destination, delta: -1 });
    expect(entry(ui).target).toEqual({
      kind: "view",
      viewId: "files",
      contentId: "notes.md",
    });
  });

  it("reveals an already open conversation rather than creating a second instance", async () => {
    const ui = await setup();
    await ui.coordinator.open({
      kind: "conversation",
      conversationId: "first",
    });
    const first = ui.session.capture().address!;
    ui.session.dispatch({ type: "new-tab" });
    await ui.coordinator.open({
      kind: "conversation",
      conversationId: "first",
    });
    expect(ui.session.capture().address).toEqual(first);
    expect(ui.session.state.document!.layout.tabs).toHaveLength(2);
    expect(
      selectedTab(ui.session.state.document!.layout)!.panes[0]!.navigation
        .entries,
    ).toHaveLength(2);
  });

  it("honors explicit pane destinations after focus changes", async () => {
    const ui = await setup();
    const ticket = ui.session.capture();
    ui.session.dispatch({ type: "split", ...ticket.address!, edge: "right" });
    const second = ui.session.capture().address!;
    expect(second).not.toEqual(ticket.address);
    await ui.coordinator.open(
      { kind: "view", viewId: "files", contentId: "one.md" },
      ticket,
    );
    const tab = selectedTab(ui.session.state.document!.layout)!;
    expect(
      currentEntry(
        tab.panes.find((pane) => pane.id === ticket.address!.paneId)!
          .navigation,
      ).target,
    ).toEqual({ kind: "view", viewId: "files", contentId: "one.md" });
    expect(
      currentEntry(
        tab.panes.find((pane) => pane.id === second.paneId)!.navigation,
      ).target,
    ).toEqual({ kind: "empty" });
  });

  it("retains reveal presentation when opening in the restored empty tab", async () => {
    const ui = await setup();
    ui.registry.registerPlugin({
      pluginId: "demo",
      enabled: true,
      views: [definition("demo:notes", () => ({ selection: "item" }))],
    });
    await ui.coordinator.reveal("demo:notes", "item");
    expect(entry(ui).presentation).toEqual({ selection: "item" });
    expect(ui.session.state.document!.layout.tabs).toHaveLength(1);
  });

  it("keeps asynchronous reveal addressed to its original pane when focus changes", async () => {
    const ui = await setup();
    const pending = deferred<{ scroll: number }>();
    const started = deferred<void>();
    ui.registry.registerPlugin({
      pluginId: "demo",
      enabled: true,
      views: [
        definition("demo:notes", () => {
          started.resolve();
          return pending.promise;
        }),
      ],
    });
    const original = ui.session.capture().address!;
    const reveal = ui.coordinator.reveal("demo:notes", "item");
    await started.promise;
    ui.session.dispatch({ type: "new-tab" });
    const other = ui.session.capture().address!;
    pending.resolve({ scroll: 12 });
    expect(await reveal).toBe(true);
    const tabs = ui.session.state.document!.layout.tabs;
    expect(
      currentEntry(
        tabs.find((tab) => tab.id === original.tabId)!.panes[0]!.navigation,
      ).presentation,
    ).toEqual({ scroll: 12 });
    expect(
      currentEntry(
        tabs.find((tab) => tab.id === other.tabId)!.panes[0]!.navigation,
      ).target,
    ).toEqual({ kind: "empty" });
  });

  it.each(["close-reopen", "unregister", "recovery", "replace", "dispose"])(
    "rejects late reveal after %s without replacing retained history",
    async (change) => {
      const ui = await setup();
      const pending = deferred<null>();
      const started = deferred<void>();
      const release = ui.registry.registerPlugin({
        pluginId: "demo",
        enabled: true,
        views: [
          definition("demo:notes", () => {
            started.resolve();
            return pending.promise;
          }),
        ],
      });
      const reveal = ui.coordinator.reveal("demo:notes", "late");
      await started.promise;
      if (change === "close-reopen") {
        ui.session.dispatch({
          type: "close-tab",
          tabId: ui.session.capture().address!.tabId,
        });
        ui.session.dispatch({ type: "reopen-tab" });
      } else if (change === "recovery") ui.registry.setRecovery(true);
      else if (change === "dispose") ui.session.dispose();
      else {
        release();
        if (change === "replace")
          ui.registry.registerPlugin({
            pluginId: "demo",
            enabled: true,
            views: [definition("demo:notes")],
          });
      }
      const before = ui.session.state.document;
      pending.resolve(null);
      expect(await reveal).toBe(false);
      expect(ui.session.state.document).toBe(before);
    },
  );

  it("rejects disabled registrations and recovery registrations without altering built-ins", async () => {
    const ui = await setup();
    const plugin = {
      pluginId: "demo",
      enabled: false,
      views: [definition("demo:notes")],
    };
    expect(() => ui.registry.registerPlugin(plugin)).toThrow(
      "layoutHost.pluginUnavailable",
    );
    ui.registry.registerPlugin({ ...plugin, enabled: true });
    ui.registry.setRecovery(true);
    expect([...ui.registry.definitions.keys()]).toEqual([
      "files",
      "conversation",
    ]);
    expect(() =>
      ui.registry.registerPlugin({ ...plugin, enabled: true }),
    ).toThrow("layoutHost.pluginUnavailable");
    await expect(
      ui.coordinator.open({ kind: "view", viewId: "demo:notes" }),
    ).rejects.toThrow("layoutHost.viewUnavailable");
  });

  it("rejects unsafe file targets before reveal providers or navigation run", async () => {
    const ui = await setup();
    const before = ui.session.state.document;
    await expect(
      ui.coordinator.reveal("files", "../outside.md"),
    ).rejects.toThrow();
    await expect(
      ui.coordinator.open({
        kind: "view",
        viewId: "files",
        contentId: "/outside.md",
      }),
    ).rejects.toThrow();
    expect(ui.session.state.document).toBe(before);
  });

  it("captures/restores plugin presentation and releases mounted resources when unavailable", async () => {
    const ui = await setup();
    const disposed = vi.fn();
    const component = defineComponent({
      props: ["presentation"],
      emits: ["presentation"],
      setup(props, { emit }) {
        onUnmounted(disposed);
        return () =>
          h(
            "button",
            { onClick: () => emit("presentation", { scroll: 42 }) },
            JSON.stringify(props.presentation),
          );
      },
    });
    const view = { ...definition("demo:notes"), component };
    const release = ui.registry.registerPlugin({
      pluginId: "demo",
      enabled: true,
      views: [view],
    });
    await ui.coordinator.open({
      kind: "view",
      viewId: "demo:notes",
      contentId: "missing-item",
    });
    const host = mount(
      defineComponent(() => () => {
        const tab = selectedTab(ui.session.state.document!.layout)!;
        return h(ViewHost, {
          ui,
          tab,
          pane: tab.panes[0]!,
          workspaceName: "Test",
        });
      }),
    );
    cleanup.push(() => host.unmount());
    await host.get("button").trigger("click");
    expect(entry(ui).presentation).toEqual({ scroll: 42 });
    const before = ui.session.state.document;
    release();
    await nextTick();
    expect(host.find(".view-chooser").exists()).toBe(true);
    expect(disposed).toHaveBeenCalledTimes(1);
    expect(ui.session.state.document).toBe(before);
    ui.registry.registerPlugin({
      pluginId: "demo",
      enabled: true,
      views: [view],
    });
    await nextTick();
    expect(host.get("button").text()).toBe('{"scroll":42}');
    const destination = ui.session.capture().address!;
    ui.session.dispatch({ type: "history", ...destination, delta: -1 });
    await nextTick();
    expect(entry(ui).target).toEqual({ kind: "empty" });
    expect(disposed).toHaveBeenCalledTimes(2);
    ui.session.dispatch({ type: "history", ...destination, delta: 1 });
    await nextTick();
    expect(entry(ui).target).toEqual({
      kind: "view",
      viewId: "demo:notes",
      contentId: "missing-item",
    });
    expect(host.get("button").text()).toBe('{"scroll":42}');
  });
});
