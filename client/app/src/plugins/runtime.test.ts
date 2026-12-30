import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createViewRegistry, type UiCoordinator } from "../layout/registry";
import { createLayoutSession } from "../layout/session";
import {
  createWorkspaceShortcuts,
  type WorkspaceShortcuts,
} from "../layout/workspace-shortcuts";
import { pluginManagementGroup } from "./management";
import { createPluginRuntime } from "./runtime";
import type { NativeServiceEntry, PluginManifest, PluginUiHost } from "./types";

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
  listen: vi.fn(),
  unlisten: vi.fn(),
  importModule: vi.fn(),
  loadHostModules: vi.fn(async () => ({ vue: { h: "synthetic-vue" }, ui: {} })),
  link: vi.fn(),
  disposeModule: vi.fn(),
  recovery: false,
  resume: vi.fn(),
  persistenceDispose: vi.fn(),
  persistenceUnwrap: vi.fn(),
  persistenceError: undefined as ((error: unknown) => void) | undefined,
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: mocks.invoke,
  isTauri: () => false,
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: mocks.listen }));
vi.mock("./module", () => ({
  importPluginModule: mocks.importModule,
  loadHostModules: mocks.loadHostModules,
}));
vi.mock("./module-source", () => ({ createPluginModule: mocks.link }));
vi.mock("./manual-persistence", () => ({
  observeManualPersistence: (
    _scope: string,
    _current: () => boolean,
    onError: (error: unknown) => void,
  ) => {
    mocks.persistenceError = onError;
    return {
      ready: Promise.resolve(),
      dispose: mocks.persistenceDispose,
      unwrap: mocks.persistenceUnwrap,
    };
  },
}));
vi.mock("../recovery", async () => {
  const { shallowRef } = await import("vue");
  const revision = shallowRef(0);
  return {
    recoveryMode: () => mocks.recovery,
    recoveryRevision: () => revision.value,
    pluginMayExecute: () => !mocks.recovery,
    resumePlugins: mocks.resume,
  };
});
const view = (id: string) => ({
  id,
  title: () => "Synthetic",
  icon: "folder",
  component: { render: () => null },
});
const descriptor = {
  name: "plugin_2a97516c354b6884_run",
  description: "Run",
  parameters: { type: "object", properties: {} },
};
function definition(
  id = "demo",
  dependencies: string[] = [],
  platforms?: PluginManifest["platforms"],
): NativeServiceEntry {
  return {
    pluginId: id,
    revision: "r1",
    incarnation: `inc-${id}`,
    generation: 7,
    tools: id === "demo" ? [descriptor] : [],
    exports: ["run"],
    source: {
      manifest: {
        schemaVersion: 3,
        id,
        name: id,
        description: "Synthetic",
        skills: [],
        serviceEntry: "service.js",
        uiEntry: "ui.js",
        dependencies,
        exports: ["run"],
        ...(platforms ? { platforms } : {}),
      },
      serviceEntry: "throw new Error('must not execute in UI')",
      uiEntry: "export default () => ({})",
      modules: {},
      skills: [],
    },
  };
}
let definitions: ReturnType<typeof definition>[];
let hosts: Map<string, PluginUiHost>;
const instances: ReturnType<typeof createPluginRuntime>[] = [];

it("pins each approved source with the preceding state revision, not the draft head", async () => {
  const { runtime } = setup();
  await runtime.ready;
  const list = mocks.invoke.getMockImplementation()!;
  const writes: string[] = [];
  mocks.invoke.mockImplementation(async (command, args) => {
    const request = args.request;
    if (command === "plugin_runtime" && request.operation === "adopt") {
      writes.push(request.expectedRevision);
      return { revision: "next" };
    }
    return list(command, args);
  });
  await runtime.applySetup(
    ["base", "feature"].map((pluginId) => ({
      pluginId,
      revision: "approved",
      incarnation: "installation",
    })),
    false,
  );
  expect(writes).toEqual(["inventory", "next"]);
  mocks.recovery = true;
  await expect(runtime.applySetup([], false, true)).rejects.toThrow(
    "native.plugins.recoveryBlocked",
  );
});
it.each(["adopt", "defer"])(
  "revokes trust even if a stale package prevents %s",
  async (failure) => {
    const invoke = mocks.invoke.getMockImplementation()!;
    let trusted = true;
    mocks.invoke.mockImplementation(async (command, args) => {
      const { request } = args;
      if (command === "plugin_runtime") {
        if (request.operation === "list")
          return { ...(await invoke(command, args)), trusted };
        if (request.operation === "adopt" || request.deferred?.length)
          throw new Error("native.plugins.stateConflict");
        if (request.operation === "trust") {
          trusted = request.trusted;
          return { trusted };
        }
      }
      return invoke(command, args);
    });
    const { runtime } = setup();
    await runtime.ready;
    const stale = [{ pluginId: "stale", incarnation: "old", revision: "old" }];
    await expect(
      runtime.applySetup(
        failure === "adopt" ? stale : [],
        false,
        false,
        failure === "defer" ? stale : [],
      ),
    ).rejects.toThrow("native.plugins.stateConflict");
    expect(runtime.state.trusted).toBe(false);
  },
);

it.each([true, false])(
  "waits for a new dependency to start before automatic activation (fails: %s)",
  async (fails) => {
    definitions = [definition("provider"), definition("demo", ["provider"])];
    const invoke = mocks.invoke.getMockImplementation()!;
    const adopted: string[] = [];
    mocks.invoke.mockImplementation(async (command, args) => {
      const { request } = args;
      if (command === "plugin_runtime" && request.operation === "adopt") {
        adopted.push(request.package.pluginId);
        return { revision: "inventory" };
      }
      const result = await invoke(command, args);
      if (command === "plugin_runtime" && request.operation === "list") {
        for (const entry of result.plugins)
          entry.enabled = adopted.includes(entry.id);
        result.trusted = true;
      }
      return result;
    });
    if (fails)
      mocks.importModule.mockResolvedValueOnce({
        default: () => {
          throw new Error("Provider failed");
        },
      });
    const { runtime } = setup();
    await runtime.ready;
    const applying = runtime.applySetup(
      definitions.map(({ pluginId, revision, incarnation }) => ({
        pluginId,
        revision: revision!,
        incarnation,
      })),
      true,
    );
    if (fails) {
      await expect(applying).rejects.toThrow("native.plugins.unavailable");
      expect(adopted).toEqual(["provider"]);
      expect(mocks.importModule).toHaveBeenCalledTimes(1);
      expect(runtime.state.plugins.find((p) => p.id === "demo")?.enabled).toBe(
        false,
      );
    } else {
      await applying;
      expect(adopted).toEqual(["provider", "demo"]);
      expect(runtime.state.plugins.every((p) => p.status === "loaded")).toBe(
        true,
      );
    }
  },
);

function setup(shortcuts?: WorkspaceShortcuts) {
  const registry = createViewRegistry("scope");
  const coordinator = {
    open: vi.fn(async () => true),
    reveal: vi.fn(async () => true),
  } as unknown as UiCoordinator;
  const runtime = createPluginRuntime({
    scope: "scope",
    registry,
    coordinator,
    shortcuts,
    isCurrent: () => true,
  });
  instances.push(runtime);
  return { runtime, registry, coordinator };
}
beforeEach(() => {
  vi.resetAllMocks();
  mocks.recovery = false;
  mocks.listen.mockResolvedValue(mocks.unlisten);
  mocks.persistenceUnwrap.mockImplementation(async (reply) => reply.value);
  definitions = [definition()];
  hosts = new Map();
  mocks.link.mockImplementation((source, entry) => ({
    url: `${source.manifest.id}:${entry}`,
    dispose: mocks.disposeModule,
  }));
  mocks.importModule.mockImplementation(async (url: string) => ({
    default: (host: PluginUiHost) => {
      const id = url.split(":")[0];
      hosts.set(id, host);
      return {
        views: [view(`${id}:main`)],
        settings: view(`${id}:settings`),
        components: { Card: { name: `${id}Card`, render: () => null } },
      };
    },
  }));
  mocks.invoke.mockImplementation(async (command, { request }) => {
    if (command === "plugin_runtime" && request.operation === "list")
      return {
        revision: "inventory",
        plugins: definitions.map((entry) => ({
          id: entry.pluginId,
          revision: entry.revision,
          incarnation: entry.incarnation,
          enabled: true,
          manifest: entry.source.manifest,
          error: null,
        })),
      };
    if (command === "plugin_executor" && request.operation === "snapshot")
      return { plugins: definitions };
    if (command === "plugin_executor" && request.operation === "invoke")
      return { outcome: "completed", value: { done: request.args } };
    throw new Error("Unexpected native command");
  });
});
afterEach(() => {
  for (const runtime of instances.splice(0)) runtime.dispose();
});

it("publishes themes under their installation identity and keeps the previous theme if a staged replacement fails", async () => {
  let variable = "--situate-text-body";
  mocks.importModule.mockImplementation(async () => ({
    default: (host: PluginUiHost) => {
      expect(host.themeVariables).toContain("--situate-navigation-surface");
      return host.themeApi === 1
        ? {
            themes: [
              {
                id: "read",
                title: "Reading",
                variables: { [variable]: "18px" },
              },
            ],
          }
        : {};
    },
  }));
  const { runtime } = setup();
  await runtime.ready;
  expect(runtime.themes).toEqual([
    {
      id: "read",
      provider: "demo",
      title: "Reading",
      key: '["demo","inc-demo","read"]',
      variables: { "--situate-text-body": "18px" },
    },
  ]);
  variable = "--situate-target-min";
  await expect(runtime.refreshGroup(["demo"])).rejects.toThrow();
  expect(runtime.themes[0]?.variables).toEqual({
    "--situate-text-body": "18px",
  });
  mocks.recovery = true;
  expect(runtime.themes).toEqual([]);
  mocks.recovery = false;
  runtime.dispose();
  expect(runtime.themes).toEqual([]);
});

describe("document source runtime", () => {
  const details = "documentLibraryDetails";
  const readOriginal = "documentLibraryReadOriginal";
  const original = { id: "synthetic-read", size: 1024 * 1024 + 2 };

  beforeEach(() => {
    const source = definition("archive");
    source.source.manifest.kind = "source";
    source.source.manifest.exports = source.exports = [
      details,
      readOriginal,
      "internal",
    ];
    source.source.manifest.uiEntry = undefined;
    source.source.uiEntry = null;
    definitions.push(source);
  });

  function mockNativeRead() {
    const fallback = mocks.invoke.getMockImplementation()!;
    const reservation = vi
      .fn<() => Promise<string>>()
      .mockResolvedValue(original.id);
    const invokeOriginal = vi.fn<() => Promise<unknown>>().mockResolvedValue({
      outcome: "completed",
      value: { original },
    });
    const release = vi
      .fn<(id: string) => Promise<void>>()
      .mockResolvedValue(undefined);
    const chunk = vi.fn<(offset: number) => Promise<ArrayBuffer | number[]>>();
    mocks.invoke.mockImplementation(async (command, args) => {
      if (command === "plugin_document_chunk") return chunk(args.offset);
      if (command === "plugin_executor") {
        if (args.request.operation === "reserveDocumentRead")
          return reservation();
        if (args.request.operation === "cancelDocumentRead")
          return release(args.request.readId);
        if (args.request.exportName === readOriginal) return invokeOriginal();
      }
      return fallback(command, args);
    });
    return { chunk, invokeOriginal, release, reservation };
  }

  it("limits calls to advertised Library exports of document sources and does not reserve a read for details", async () => {
    const { reservation } = mockNativeRead();
    const { runtime } = setup();
    await runtime.ready;
    const args = { locale: "de" };
    await expect(
      runtime.invokeDocumentSource("archive", details, args),
    ).resolves.toEqual({ done: args });
    for (const [id, name] of [
      ["demo", details],
      ["archive", "internal"],
      ["archive", "documentLibrarySearch"],
      ["missing", details],
      ["archive", readOriginal],
    ]) {
      await expect(
        runtime.invokeDocumentSource(id, name, args),
      ).rejects.toThrow("native.plugins.unavailable");
    }
    await runtime.withQuiescent(["archive"], async () => {
      await expect(
        runtime.invokeDocumentSource("archive", details, args),
      ).rejects.toThrow("native.plugins.unavailable");
    });
    expect(reservation).not.toHaveBeenCalled();
    expect(
      mocks.invoke.mock.calls.filter(
        ([, input]) => input.request?.operation === "invoke",
      ),
    ).toEqual([
      [
        "plugin_executor",
        {
          scope: "scope",
          request: {
            operation: "invoke",
            pluginId: "archive",
            exportName: details,
            generation: 7,
            args,
          },
        },
      ],
    ]);
  });

  it("keeps the original readable until cancellation and assembles bounded binary and array replies", async () => {
    const { chunk, release } = mockNativeRead();
    const first = new Uint8Array(1024 * 1024).fill(7);
    chunk.mockResolvedValueOnce(first.buffer).mockResolvedValueOnce([21, 32]);
    const { runtime } = setup();
    await runtime.ready;
    const abort = new AbortController();
    const args = { ref: { id: "receipt" } };
    await expect(
      runtime.invokeDocumentSource("archive", readOriginal, args, abort.signal),
    ).resolves.toEqual({ original });
    expect(mocks.invoke).toHaveBeenCalledWith("plugin_executor", {
      scope: "scope",
      request: {
        operation: "invoke",
        pluginId: "archive",
        exportName: readOriginal,
        generation: 7,
        args,
        readId: original.id,
      },
    });
    expect(release).not.toHaveBeenCalled();
    const bytes = await runtime.readDocumentBytes(original, abort.signal);
    expect(bytes.length).toBe(1024 * 1024 + 2);
    expect(Array.from(bytes.slice(-3))).toEqual([7, 21, 32]);
    expect(chunk.mock.calls).toEqual([[0], [1024 * 1024]]);
    abort.abort();
    expect(release).toHaveBeenCalledExactlyOnceWith(original.id);
  });

  it("rejects malformed chunk lengths and invalid handle sizes before returning bytes", async () => {
    const { chunk } = mockNativeRead();
    const { runtime } = setup();
    await runtime.ready;
    const { signal } = new AbortController();
    for (const size of [1.5, 0, 32 * 1024 * 1024 + 1]) {
      await expect(
        runtime.readDocumentBytes({ id: original.id, size }, signal),
      ).rejects.toThrow("native.plugins.tooLarge");
    }
    expect(chunk).not.toHaveBeenCalled();
    chunk.mockResolvedValueOnce([7]);
    await expect(
      runtime.readDocumentBytes({ id: original.id, size: 2 }, signal),
    ).rejects.toThrow("native.plugins.unavailable");
  });

  it("discards bytes that arrive after cancellation instead of asking for another chunk", async () => {
    const { chunk } = mockNativeRead();
    const { runtime } = setup();
    await runtime.ready;
    const abort = new AbortController();
    chunk.mockImplementationOnce(async () => {
      abort.abort();
      return new ArrayBuffer(1024 * 1024);
    });
    await expect(
      runtime.readDocumentBytes(original, abort.signal),
    ).rejects.toMatchObject({ name: "AbortError" });
    await expect(
      runtime.readDocumentBytes(original, abort.signal),
    ).rejects.toMatchObject({ name: "AbortError" });
    expect(chunk.mock.calls).toEqual([[0]]);
  });

  it("releases an original reserved after cancellation without dispatching the source invocation", async () => {
    const { invokeOriginal, release, reservation } = mockNativeRead();
    const { runtime } = setup();
    await runtime.ready;
    const abort = new AbortController();
    reservation.mockImplementationOnce(async () => {
      abort.abort();
      return original.id;
    });
    await expect(
      runtime.invokeDocumentSource("archive", readOriginal, {}, abort.signal),
    ).rejects.toThrow("native.plugins.unavailable");
    expect(release).toHaveBeenCalledExactlyOnceWith(original.id);
    expect(invokeOriginal).not.toHaveBeenCalled();
    await expect(
      runtime.invokeDocumentSource("archive", readOriginal, {}, abort.signal),
    ).rejects.toMatchObject({ name: "AbortError" });
    expect(reservation).toHaveBeenCalledTimes(1);
  });

  it("releases a failed read and lets a waiting source update run only after it settles", async () => {
    const { invokeOriginal, release } = mockNativeRead();
    const { runtime } = setup();
    await runtime.ready;
    let fail!: (cause: Error) => void;
    invokeOriginal.mockImplementationOnce(
      () =>
        new Promise((_, reject) => {
          fail = reject;
        }),
    );
    const abort = new AbortController();
    const opened = runtime.invokeDocumentSource(
      "archive",
      readOriginal,
      {},
      abort.signal,
    );
    await vi.waitFor(() => expect(invokeOriginal).toHaveBeenCalledTimes(1));
    const update = vi.fn(async () =>
      expect(release).toHaveBeenCalledExactlyOnceWith(original.id),
    );
    const drained = runtime.withQuiescent(["archive"], update);
    expect(runtime.runningActions("archive")).toBe(1);
    expect(update).not.toHaveBeenCalled();
    fail(new Error("native.plugins.unavailable"));
    await expect(opened).rejects.toThrow("native.plugins.unavailable");
    await drained;
    expect(update).toHaveBeenCalledTimes(1);
    abort.abort();
    expect(release).toHaveBeenCalledTimes(1);
    expect(runtime.runningActions("archive")).toBe(0);
  });

  it("rejects an original returned by a source that retired while the read was in progress", async () => {
    const { invokeOriginal, release } = mockNativeRead();
    const { runtime } = setup();
    await runtime.ready;
    invokeOriginal.mockImplementationOnce(async () => {
      runtime.dispose();
      return { outcome: "completed", value: { original } };
    });
    await expect(
      runtime.invokeDocumentSource(
        "archive",
        readOriginal,
        {},
        new AbortController().signal,
      ),
    ).rejects.toThrow("native.plugins.unavailable");
    expect(release).toHaveBeenCalledExactlyOnceWith(original.id);
  });
});

describe("plugin UI runtime", () => {
  it("registers an available key without stealing an existing one, then composes host actions in the returned pane", async () => {
    const store = createWorkspaceShortcuts("scope", "windows");
    const session = createLayoutSession("scope", {
      load: async () => ({ revision: null, data: null }),
      save: async () => ({ revision: null, data: null }),
    });
    await session.load();
    const original = session.capture().address;
    const unbind = store.bindLayout((action, guard) =>
      session.runAction(action, "plugin", guard),
    );
    let former: PluginUiHost | undefined;
    mocks.importModule.mockImplementationOnce(async () => ({
      default: (host: PluginUiHost) => {
        former = host;
        return {
          shortcuts: [
            {
              id: "open",
              title: "Open example beside the chat",
              defaults: { windows: "Control+J" },
              async run() {
                const split = await host.layout.splitPane("right");
                if (split.status === "applied") {
                  await host.layout.focusPane("left");
                  await host.layout.openInPane(split.pane, {
                    kind: "view",
                    viewId: "files",
                    contentId: "example.md",
                  });
                }
              },
            },
            {
              id: "contested",
              title: "Contested",
              defaults: { windows: "Control+T" },
              run() {},
            },
          ],
        };
      },
    }));
    const { runtime, coordinator } = setup(store);
    try {
      await runtime.ready;
      expect(
        store.rows.value.find((row) => row.id === "layout.new-tab")?.keys,
      ).toBe("Control+T");
      expect(
        store.rows.value.find((row) => row.id === "demo:contested")?.keys,
      ).toBeNull();
      expect(store.actionForKey("Control+J")).toBe("demo:open");
      await expect(store.run("demo:open", "keyboard")).resolves.toBe(true);
      expect(session.capture().address).toEqual(original);
      const second = session.state.document?.layout.tabs[0]?.panes[1];
      expect(second).toBeDefined();
      expect(coordinator.open).toHaveBeenCalledExactlyOnceWith(
        { kind: "view", viewId: "files", contentId: "example.md" },
        expect.objectContaining({
          address: { tabId: original?.tabId, paneId: second?.id },
        }),
        expect.any(Object),
      );
      runtime.dispose();
      expect(store.rows.value.some((row) => row.group === "plugins")).toBe(
        false,
      );
      await expect(former?.layout.createTab()).resolves.toEqual({
        status: "unavailable",
      });
    } finally {
      unbind();
      session.dispose();
    }
  });
  it("calls built-in and owned actions without depending on a shortcut", async () => {
    definitions = [definition(), definition("other")];
    const store = createWorkspaceShortcuts("scope", "windows");
    store.bindLayout(async () => ({ status: "unchanged" }));
    const builtin = vi.fn(async () => true);
    store.bindActions(builtin);
    const own = vi.fn();
    const other = vi.fn();
    mocks.importModule.mockImplementation(async (url: string) => ({
      default: (host: PluginUiHost) => {
        const id = url.split(":")[0];
        hosts.set(id, host);
        return {
          actions: [
            {
              id: "prepare",
              title: "Prepare a note",
              shortcut: false,
              run: id === "demo" ? own : other,
            },
            {
              id: "manual",
              title: "Read a note",
              shortcut: {},
              run: own,
            },
          ],
        };
      },
    }));
    const { runtime } = setup(store);
    await runtime.ready;
    const actions = hosts.get("demo")!.actions;
    expect(store.rows.value.some((row) => row.id === "demo:prepare")).toBe(
      false,
    );
    expect(
      store.rows.value.find((row) => row.id === "demo:manual")?.keys,
    ).toBeNull();
    expect(actions.bind("demo:prepare").shortcut).toBeUndefined();
    await expect(actions.bind("demo:prepare").onClick()).resolves.toBe(true);
    expect(own).toHaveBeenCalledTimes(1);
    await expect(actions.run("navigation.settings")).resolves.toBe(true);
    expect(builtin).toHaveBeenCalledExactlyOnceWith(
      { type: "open-view", viewId: "settings" },
      "plugin",
      expect.any(Function),
    );
    await expect(actions.run("other:prepare")).resolves.toBe(false);
    expect(other).not.toHaveBeenCalled();
    mocks.recovery = true;
    await expect(actions.run("demo:prepare")).resolves.toBe(false);
    await expect(actions.run("navigation.settings")).resolves.toBe(false);
    runtime.dispose();
    mocks.recovery = false;
    await expect(actions.run("demo:prepare")).resolves.toBe(false);
    expect(own).toHaveBeenCalledTimes(1);
  });
  it("does not load a macOS-only UI entry on Windows", async () => {
    definitions = [definition(), definition("mac-only", [], ["macos"])];
    const native = mocks.invoke.getMockImplementation()!;
    mocks.invoke.mockImplementation(async (command, args) => {
      if (command === "plugin_runtime" && args.request.operation === "list")
        return { ...(await native(command, args)), platform: "windows" };
      return native(command, args);
    });

    const { runtime } = setup();
    await runtime.ready;

    expect(
      runtime.state.plugins.find((plugin) => plugin.id === "mac-only"),
    ).toMatchObject({
      blockedBy: { reason: "platform", pluginId: "mac-only" },
    });
    expect(mocks.importModule).toHaveBeenCalledExactlyOnceWith("demo:ui");
  });

  it.each([
    ["windows", "situate-gmail", "bundledGmailAvailable", false, false],
    ["windows", "situate-gmail", "bundledGmailAvailable", true, true],
    ["windows", "situate-google", "bundledGoogleAvailable", false, false],
    ["windows", "situate-google", "bundledGoogleAvailable", true, true],
    ["ios", "situate-google", "bundledGoogleAvailable", false, false],
    ["ios", "situate-google", "bundledGoogleAvailable", true, true],
    ["ios", "situate-gmail", "bundledGmailAvailable", true, false],
  ])(
    "%s: %s with %s=%s has executable views and consumers: %s",
    async (platform, id, flag, available, executable) => {
      definitions = [
        definition(id, [], ["macos"]),
        definition("calendar-briefing", [id]),
        definition("mac-only", [], ["macos"]),
      ];
      const native = mocks.invoke.getMockImplementation()!;
      mocks.invoke.mockImplementation(async (command, args) => {
        const reply = await native(command, args);
        if (command === "plugin_runtime" && args.request.operation === "list")
          return { ...reply, platform, [flag]: available };
        return reply;
      });

      const { runtime } = setup();
      await runtime.ready;
      expect(mocks.importModule.mock.calls).toEqual(
        executable ? [[`${id}:ui`], ["calendar-briefing:ui"]] : [],
      );
    },
  );

  it.each([false, true])(
    "loads a general plugin with retained tools and exports (source: %s)",
    async (source) => {
      const provider = definition();
      const consumer = definition("consumer", ["demo"]);
      const conforming = definition("conforming");
      const manifest = {
        ...provider.source.manifest,
        kind: "tool" as const,
        exports: source ? ["run", "documentSourceDescribe"] : ["run"],
      };
      const legacy = {
        ...provider,
        exports: manifest.exports,
        source: { ...provider.source, manifest },
      };
      definitions = [
        legacy,
        consumer,
        {
          ...conforming,
          source: {
            ...conforming.source,
            manifest: { ...conforming.source.manifest, kind: "connection" },
          },
        },
      ];
      const before = structuredClone(definitions);
      mocks.importModule.mockImplementation(async (url: string) => ({
        default: (host: PluginUiHost) => {
          const id = url.split(":")[0];
          hosts.set(id, host);
          return { settings: view(`${id}:settings`) };
        },
      }));
      for (let opening = 0; opening < 2; opening++) {
        const { runtime } = setup();
        await runtime.ready;
        const plugins = runtime.state.plugins;
        expect(plugins.map(pluginManagementGroup)).toEqual([
          "tool",
          "tool",
          "connection",
        ]);
        expect(plugins[0]).toMatchObject({
          id: "demo",
          revision: "r1",
          incarnation: "inc-demo",
          settingsId: "demo:settings",
        });
        expect(runtime.getToolDescriptors()).toEqual([descriptor]);
        await expect(
          hosts
            .get("consumer")!
            .dependencies.invoke("demo", "run", { fixture: 42 }),
        ).resolves.toEqual({ done: { fixture: 42 } });
        if (source)
          await expect(
            hosts
              .get("consumer")!
              .dependencies.invoke("demo", "documentSourceDescribe", {}),
          ).resolves.toEqual({ done: {} });
        runtime.dispose();
      }
      expect(definitions).toEqual(before);
      expect(
        mocks.invoke.mock.calls.map(([, { request }]) => request.operation),
      ).not.toContain("setEnabled");
    },
  );
  it("keeps healthy capabilities available and exposes native initialization failures", async () => {
    definitions = [definition("broken"), definition()];
    const native = mocks.invoke.getMockImplementation()!;
    mocks.invoke.mockImplementation(async (command, args) => {
      if (
        command === "plugin_executor" &&
        args.request.operation === "snapshot"
      )
        return {
          plugins: definitions.filter((entry) => entry.pluginId !== "broken"),
          unavailable: [
            {
              pluginId: "broken",
              pluginName: "Broken",
              reason: "initializationUnavailable",
              error: "native.plugins.readFailed",
            },
          ],
        };
      return native(command, args);
    });
    const { runtime } = setup();
    await runtime.ready;
    expect(
      runtime.state.plugins.find((plugin) => plugin.id === "broken"),
    ).toMatchObject({ status: "failed", error: "native.plugins.readFailed" });
    expect(
      runtime.state.plugins.find((plugin) => plugin.id === "demo")?.status,
    ).toBe("loaded");
    expect(runtime.getToolDescriptors()).toEqual([descriptor]);
    expect(mocks.importModule).toHaveBeenCalledTimes(1);
  });
  it("imports only the UI entry and retains serializable native descriptors", async () => {
    const { runtime } = setup();
    await runtime.ready;
    expect(runtime.state.plugins[0].status).toBe("loaded");
    expect(mocks.link).toHaveBeenCalledWith(definitions[0].source, "ui");
    expect(mocks.importModule).toHaveBeenCalledExactlyOnceWith("demo:ui");
    expect(runtime.getToolDescriptors()).toEqual([descriptor]);
    expect(() => structuredClone(runtime.getToolDescriptors())).not.toThrow();
    expect(mocks.disposeModule).not.toHaveBeenCalled();
    expect(hosts.get("demo")).not.toHaveProperty("files");
    expect(hosts.get("demo")).not.toHaveProperty("signal");
    runtime.dispose();
    expect(mocks.disposeModule).toHaveBeenCalledOnce();
  });

  it("registers installed views and settings with a default when their icons cannot render", async () => {
    const legacyView = {
      id: "demo:main",
      title: () => "Legacy",
      component: { render: () => null },
    };
    mocks.importModule.mockResolvedValue({
      default: () => ({
        views: [legacyView],
        settings: { ...legacyView, id: "demo:settings", icon: "unknown" },
      }),
    });
    const { runtime, registry } = setup();
    await runtime.ready;
    expect(runtime.state.plugins[0].status).toBe("loaded");
    expect(registry.definitions.get("demo:main")?.icon).toBe("plugins");
    expect(registry.definitions.get("demo:settings")?.icon).toBe("plugins");
    expect(registry.browsableViews.map((view) => view.id)).toEqual([
      "demo:main",
    ]);
    expect(legacyView).not.toHaveProperty("icon");
  });

  it("takes one native snapshot per refresh without reimporting unchanged UI", async () => {
    const { runtime } = setup();
    await runtime.ready;
    await runtime.refresh(undefined, true);
    expect(
      mocks.invoke.mock.calls.filter(
        ([command, { request }]) =>
          command === "plugin_executor" && request.operation === "snapshot",
      ),
    ).toHaveLength(2);
    expect(mocks.importModule).toHaveBeenCalledOnce();
  });

  it("sends manual service calls through native generation admission", async () => {
    const { runtime } = setup();
    await runtime.ready;
    expect(
      await hosts.get("demo")!.service.invoke("run", { value: 2 }),
    ).toEqual({ done: { value: 2 } });
    expect(mocks.invoke).toHaveBeenLastCalledWith("plugin_executor", {
      scope: "scope",
      request: {
        operation: "invoke",
        pluginId: "demo",
        exportName: "run",
        args: { value: 2 },
        generation: 7,
      },
    });
    await expect(
      hosts.get("demo")!.service.invoke("missing", {}),
    ).rejects.toThrow("native.plugins.unavailable");
  });

  it("marks a direct service call made during a user gesture and preserves mail uncertainty", async () => {
    const { runtime } = setup();
    await runtime.ready;
    vi.stubGlobal("navigator", { userActivation: { isActive: true } });
    try {
      mocks.invoke.mockRejectedValueOnce("native.plugins.smtpUncertain");
      await expect(
        hosts.get("demo")!.service.invoke("run", {}),
      ).rejects.toThrow("native.plugins.smtpUncertain");
      expect(mocks.invoke).toHaveBeenLastCalledWith(
        "plugin_executor",
        expect.objectContaining({
          request: expect.objectContaining({ userActivated: true }),
        }),
      );
      mocks.invoke.mockRejectedValueOnce(
        "native.plugins.smtpUncertain: synthetic detail",
      );
      await expect(
        hosts.get("demo")!.service.invoke("run", {}),
      ).rejects.toThrow("plugins.executionFailed");
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("admits plugin AI actions for the live UI generation and returns native results", async () => {
    const { runtime, coordinator } = setup();
    await runtime.ready;
    const { ai } = hosts.get("demo")!;
    const start = { conversationId: "next", opened: true, started: true };
    mocks.invoke
      .mockResolvedValueOnce(start)
      .mockResolvedValueOnce("A short summary");
    await expect(ai.startChat("Review my outline")).resolves.toEqual(start);
    expect(mocks.invoke).toHaveBeenLastCalledWith("plugin_executor", {
      scope: "scope",
      request: {
        operation: "ai",
        pluginId: "demo",
        generation: 7,
        request: { kind: "startChat", prompt: "Review my outline" },
      },
    });
    await expect(ai.prompt("Summarize the outline")).resolves.toBe(
      "A short summary",
    );
    expect(mocks.invoke).toHaveBeenLastCalledWith("plugin_executor", {
      scope: "scope",
      request: {
        operation: "ai",
        pluginId: "demo",
        generation: 7,
        request: { kind: "prompt", prompt: "Summarize the outline" },
      },
    });
    expect(coordinator.open).not.toHaveBeenCalled();
    mocks.invoke.mockRejectedValueOnce("native.ai.prompt.modelUnavailable");
    await expect(
      ai.prompt("Summarize the outline", { model: "unavailable" }),
    ).rejects.toThrow("native.ai.prompt.modelUnavailable");
    expect(runtime.runningActions("demo")).toBe(0);
    runtime.dispose();
    const calls = mocks.invoke.mock.calls.length;
    await expect(
      ai.startChat("A request from the disposed instance"),
    ).rejects.toThrow("plugins.workspaceUnavailable");
    expect(mocks.invoke).toHaveBeenCalledTimes(calls);
  });

  it("opens a draft with text attachments through the live view host", async () => {
    const { runtime, coordinator } = setup();
    await runtime.ready;
    const { chat } = hosts.get("demo")!;
    const draft = {
      conversationId: "draft",
      opened: false,
      placementError: "pane_limit",
    };
    const options = {
      attachments: [{ label: "Inbox item", text: "Selected note: Ticket 17" }],
      placement: {
        kind: "new_pane",
        edge: "right",
        anchorPaneId: "inbox",
      } as const,
    };
    mocks.invoke.mockResolvedValueOnce(draft);
    await expect(chat.openDraft(options)).resolves.toEqual(draft);
    expect(mocks.invoke).toHaveBeenLastCalledWith("plugin_executor", {
      scope: "scope",
      request: {
        operation: "ai",
        pluginId: "demo",
        generation: 7,
        request: { kind: "openDraft", ...options },
      },
    });
    expect(coordinator.open).not.toHaveBeenCalled();
    runtime.dispose();
    const calls = mocks.invoke.mock.calls.length;
    await expect(chat.openDraft(options)).rejects.toThrow(
      "plugins.workspaceUnavailable",
    );
    expect(mocks.invoke).toHaveBeenCalledTimes(calls);
  });

  it("keeps native invocation failures observable", async () => {
    const { runtime } = setup();
    await runtime.ready;
    mocks.invoke.mockRejectedValueOnce(new Error("native.plugins.unavailable"));
    await expect(hosts.get("demo")!.service.invoke("run", {})).rejects.toThrow(
      "native.plugins.unavailable",
    );
    expect(runtime.runningActions("demo")).toBe(0);
    expect(runtime.state.status).toBe("ready");
    expect(runtime.state.error).toBeNull();
    const inventory = runtime.state.plugins;
    await runtime.synchronizeInventory();
    expect(runtime.state.plugins).toBe(inventory);
    expect(runtime.state.error).toBeNull();
    expect(runtime.getToolDescriptors()).toEqual([descriptor]);
  });

  it("shares host modules across views and invokes a loaded service without refreshing", async () => {
    definitions = Array.from({ length: 16 }, (_, i) =>
      definition(`sample-${i}`),
    );
    const { runtime } = setup();
    await runtime.ready;
    expect(hosts.size).toBe(16);
    expect(mocks.loadHostModules).toHaveBeenCalledOnce();
    expect(mocks.invoke).toHaveBeenCalledTimes(2);
    mocks.invoke.mockClear();
    const result = await hosts.get("sample-0")!.service.invoke("run", {});
    expect(result).toEqual({ done: {} });
    expect(mocks.invoke).toHaveBeenCalledExactlyOnceWith(
      "plugin_executor",
      expect.objectContaining({
        request: expect.objectContaining({
          operation: "invoke",
          generation: 7,
        }),
      }),
    );
  });

  it.each([
    ["windows", "situate-gmail", "bundledGmailAvailable"],
    ["ios", "situate-google", "bundledGoogleAvailable"],
  ])(
    "retries an unreadable %s bundle without a revision change",
    async (platform, id, flag) => {
      definitions = [definition(id, [], ["macos"])];
      const native = mocks.invoke.getMockImplementation()!;
      let available: boolean | null = null;
      mocks.invoke.mockImplementation(async (command, args) => {
        if (command !== "plugin_runtime" || args.request.operation !== "list")
          return native(command, args);
        if (args.request.knownRevision) return { unchanged: true };
        return {
          ...(await native(command, args)),
          platform,
          [flag]: available,
        };
      });
      const { runtime } = setup();
      await runtime.ready;
      expect(hosts.has(id)).toBe(false);

      available = true;
      await runtime.synchronizeInventory();
      expect(hosts.has(id)).toBe(true);
      mocks.invoke.mockClear();
      await runtime.synchronizeInventory();
      expect(mocks.invoke).toHaveBeenCalledExactlyOnceWith(
        "plugin_runtime",
        expect.objectContaining({
          request: { operation: "list", knownRevision: "inventory" },
        }),
      );
    },
  );

  it("keeps unchanged inventory cheap and reuses a changed poll for refresh", async () => {
    const { runtime } = setup();
    await runtime.ready;
    mocks.invoke.mockClear();
    mocks.invoke.mockResolvedValueOnce({ unchanged: true });
    await runtime.synchronizeInventory();
    expect(mocks.invoke).toHaveBeenCalledExactlyOnceWith(
      "plugin_runtime",
      expect.objectContaining({
        request: { operation: "list", knownRevision: "inventory" },
      }),
    );
    expect(hosts.get("demo")).toBeDefined();
    mocks.invoke.mockClear();
    definitions = [];
    await runtime.synchronizeInventory();
    expect(mocks.invoke).toHaveBeenCalledTimes(1);
    expect(runtime.state.plugins).toEqual([]);
  });

  it("does not invalidate loaded plugins while a source writer holds the history", async () => {
    const { runtime } = setup();
    await runtime.ready;
    const inventory = runtime.state.plugins;
    mocks.invoke.mockRejectedValueOnce("native.plugins.stateBusy");

    await runtime.synchronizeInventory();

    expect(runtime.state.status).toBe("ready");
    expect(runtime.state.plugins).toBe(inventory);
    expect(runtime.getToolDescriptors()).toEqual([descriptor]);
  });

  it("retains confirmed inventory on read failure and reconciles on retry", async () => {
    const { runtime } = setup();
    await runtime.ready;
    const inventory = runtime.state.plugins;
    const host = hosts.get("demo")!;
    mocks.invoke.mockRejectedValueOnce("native.plugins.readFailed");
    await expect(runtime.synchronizeInventory()).rejects.toThrow(
      "native.plugins.readFailed",
    );
    expect(runtime.state.status).toBe("failed");
    expect(runtime.state.error).toBe("native.plugins.readFailed");
    expect(runtime.state.plugins).toBe(inventory);
    expect(runtime.getToolDescriptors()).toEqual([]);
    await expect(host.service.invoke("run", {})).rejects.toThrow(
      "native.plugins.unavailable",
    );
    await runtime.synchronizeInventory();
    expect(runtime.state.status).toBe("ready");
    expect(runtime.state.error).toBeNull();
    expect(runtime.state.plugins.map((plugin) => plugin.id)).toEqual(["demo"]);
    expect(runtime.getToolDescriptors()).toEqual([descriptor]);
  });

  it("clears an initial inventory failure only after a successful retry", async () => {
    mocks.invoke.mockRejectedValueOnce("native.plugins.readFailed");
    const { runtime } = setup();
    const initial = runtime.ready;
    await expect(initial).rejects.toThrow("native.plugins.readFailed");
    expect(runtime.state.status).toBe("failed");
    expect(runtime.state.error).toBe("native.plugins.readFailed");
    await runtime.refresh(undefined, true);
    expect(runtime.state.status).toBe("ready");
    expect(runtime.state.error).toBeNull();
    expect(runtime.state.plugins).toHaveLength(1);
    await expect(initial).rejects.toThrow("native.plugins.readFailed");
    expect(runtime.state.error).toBeNull();
  });

  it("keeps uncertain enable failures local and admission closed until reconciliation", async () => {
    const { runtime } = setup();
    await runtime.ready;
    const host = hosts.get("demo")!;
    mocks.invoke.mockRejectedValueOnce("native.plugins.stateOutcomeUnknown");
    await expect(runtime.setEnabled("demo", true)).rejects.toThrow(
      "native.plugins.stateOutcomeUnknown",
    );
    expect(runtime.state.status).toBe("ready");
    expect(runtime.state.error).toBeNull();
    expect(runtime.state.actionError).toBe(
      "native.plugins.stateOutcomeUnknown",
    );
    expect(runtime.state.plugins).toHaveLength(1);
    await expect(host.service.invoke("run", {})).rejects.toThrow(
      "native.plugins.unavailable",
    );
    runtime.dismissActionError();
    await expect(runtime.setEnabled("demo", true)).rejects.toThrow(
      "native.plugins.stateInvalid",
    );
    await runtime.synchronizeInventory();
    expect(runtime.state.actionError).toBeNull();
    expect(runtime.getToolDescriptors()).toEqual([descriptor]);
    expect(await hosts.get("demo")!.service.invoke("run", {})).toEqual({
      done: {},
    });
  });

  it("preserves a native version rejection without treating the inventory as uncertain", async () => {
    const { runtime } = setup();
    await runtime.ready;
    const failure = JSON.stringify({
      key: "native.plugins.requiresAppVersion",
      params: { version: "2026.12.1" },
    });
    mocks.invoke.mockRejectedValueOnce(failure);
    await expect(runtime.setEnabled("demo", true)).rejects.toBe(failure);
    expect(runtime.state.error).toBeNull();
    expect(runtime.state.actionError).toBeNull();
    expect(runtime.getToolDescriptors()).toEqual([descriptor]);
  });

  it("explains version-blocked dependencies transitively without registering their views", async () => {
    const future = definition("future");
    future.source.manifest.minimumAppVersion = "2026.12.1";
    definitions = [
      definition(),
      definition("outer", ["inner"]),
      definition("inner", ["future"]),
      future,
    ];
    mocks.invoke.mockResolvedValueOnce({
      revision: "inventory",
      plugins: definitions.map((entry) => ({
        id: entry.pluginId,
        revision: entry.revision,
        incarnation: entry.incarnation,
        manifest: entry.source.manifest,
        enabled: entry !== future,
        ...(entry === future ? { requiredAppVersion: "2026.12.1" } : {}),
        error: null,
      })),
    });
    const { registry, runtime } = setup();
    await runtime.ready;
    for (const id of ["outer", "inner"]) {
      expect(
        runtime.state.plugins.find((entry) => entry.id === id)?.blockedBy,
      ).toEqual({
        reason: "version",
        pluginId: "future",
        version: "2026.12.1",
      });
      expect(registry.definitions.has(`${id}:main`)).toBe(false);
    }
    expect(registry.definitions.has("future:main")).toBe(false);
    expect(registry.definitions.has("demo:main")).toBe(true);
  });

  it("keeps persistence failures local and reconciles unchanged inventory", async () => {
    const { runtime } = setup();
    await runtime.ready;
    mocks.persistenceError!("native.plugins.stateOutcomeUnknown");
    expect(runtime.state.error).toBeNull();
    expect(runtime.state.status).toBe("ready");
    expect(runtime.state.plugins).toHaveLength(1);
    expect(runtime.state.actionError).toBe(
      "native.plugins.stateOutcomeUnknown",
    );
    await runtime.synchronizeInventory();
    expect(runtime.state.actionError).toBeNull();
    expect(runtime.state.error).toBeNull();
  });

  it("retains cleanup failures as dismissible notices without losing inventory", async () => {
    const imported = mocks.importModule.getMockImplementation()!;
    mocks.importModule.mockImplementation(async (...args) => {
      const module = await imported(...args);
      return {
        default: (host: PluginUiHost) => ({
          ...module.default(host),
          dispose: () => {
            throw new Error("Synthetic cleanup failure");
          },
        }),
      };
    });
    const { runtime } = setup();
    await runtime.ready;
    await runtime.refresh();
    expect(runtime.state.status).toBe("ready");
    expect(runtime.state.plugins).toHaveLength(1);
    expect(runtime.state.error).toBeNull();
    expect(runtime.state.actionError).toBe("plugins.cleanupFailed");
    runtime.dismissActionError();
    expect(runtime.state.actionError).toBeNull();
    expect(runtime.state.plugins).toHaveLength(1);
  });

  it("returns the failed dependency to a view without exposing a raw error", async () => {
    definitions = [definition("demo", ["provider"]), definition("provider")];
    const { runtime } = setup();
    await runtime.ready;
    const chain = [
      { pluginId: "provider", exportName: "run", code: "incompleteThread" },
    ];
    for (const [error, message] of [
      ["native.plugins.dependencyFailed", "native.plugins.dependencyFailed"],
      ["private detail", "plugins.executionFailed"],
    ]) {
      mocks.invoke.mockResolvedValueOnce({
        outcome: "dependencyFailed",
        error,
        effect: "unknown",
        dependencyChain: chain,
      });
      await expect(
        hosts.get("demo")!.dependencies.invoke("provider", "run", {}),
      ).rejects.toMatchObject({
        message,
        outcome: "unknown",
        dependencyChain: chain,
      });
    }
  });

  it("provides only declared dependency service and component exports", async () => {
    definitions = [definition("demo", ["provider"]), definition("provider")];
    const { runtime } = setup();
    await runtime.ready;
    const host = hosts.get("demo")!;
    expect(host.dependencies.component("provider", "Card")).toHaveProperty(
      "name",
      "providerCard",
    );
    expect(await host.dependencies.invoke("provider", "run", 1)).toEqual({
      done: 1,
    });
    await expect(host.dependencies.invoke("other", "run", {})).rejects.toThrow(
      "native.plugins.unavailable",
    );
    expect(() => host.dependencies.component("other", "Card")).toThrow(
      "native.plugins.unavailable",
    );
  });

  it("preserves guarded host navigation and invalidates retained UI on disposal", async () => {
    const { runtime, coordinator } = setup();
    await runtime.ready;
    const host = hosts.get("demo")!;
    await host.navigation.reveal("demo:main", "item");
    expect(coordinator.reveal).toHaveBeenCalled();
    runtime.dispose();
    await expect(host.service.invoke("run", {})).rejects.toThrow(
      "plugins.workspaceUnavailable",
    );
    expect(() => host.navigation.reveal("demo:main", "item")).toThrow(
      "plugins.workspaceUnavailable",
    );
    expect(runtime.getToolDescriptors()).toEqual([]);
  });

  it("does not snapshot or import plugins during plugin-free recovery", async () => {
    mocks.recovery = true;
    const { runtime } = setup();
    await runtime.ready;
    expect(runtime.state.plugins[0].status).toBe("suppressed");
    expect(mocks.link).not.toHaveBeenCalled();
    expect(
      mocks.invoke.mock.calls.some(
        ([command]) => command === "plugin_executor",
      ),
    ).toBe(false);
  });

  it("supports service-only plugins without loading Vue modules", async () => {
    definitions[0].source.uiEntry = null;
    const { runtime } = setup();
    await runtime.ready;
    expect(runtime.getToolDescriptors()).toEqual([descriptor]);
    expect(mocks.importModule).not.toHaveBeenCalled();
  });

  it("fails a mismatched captured revision before importing UI", async () => {
    const original = mocks.invoke.getMockImplementation()!;
    mocks.invoke.mockImplementation(async (...args) => {
      const result = await original(...args);
      if (args[0] === "plugin_executor")
        return { plugins: [{ ...definitions[0], revision: "other" }] };
      return result;
    });
    const { runtime } = setup();
    await runtime.ready;
    expect(runtime.state.plugins[0].status).toBe("failed");
    expect(mocks.importModule).not.toHaveBeenCalled();
    expect(runtime.getToolDescriptors()).toEqual([]);
  });

  it("rejects combined-factory contributions and cleans up linked UI modules", async () => {
    mocks.importModule.mockResolvedValue({
      default: () => ({ tools: [{ execute: () => null }] }),
    });
    const { runtime } = setup();
    await runtime.ready;
    expect(runtime.state.plugins[0].error).toBe("plugins.invalidContributions");
    expect(mocks.disposeModule).toHaveBeenCalledOnce();
  });

  it("waits for manual service work before a quiescent publication", async () => {
    const { runtime } = setup();
    await runtime.ready;
    let finish!: (value: unknown) => void;
    mocks.invoke.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    );
    const work = hosts.get("demo")!.service.invoke("run", {});
    const publish = vi.fn(async () => undefined);
    const quiet = runtime.withQuiescent(["demo"], publish);
    expect(publish).not.toHaveBeenCalled();
    await expect(hosts.get("demo")!.service.invoke("run", {})).rejects.toThrow(
      "native.plugins.unavailable",
    );
    finish({ done: true });
    await work;
    await quiet;
    expect(publish).toHaveBeenCalledOnce();
  });

  it("releases graph URLs when a UI import fails without exposing plugin errors", async () => {
    mocks.importModule.mockRejectedValue(new Error("Synthetic private source"));
    const { runtime } = setup();
    await runtime.ready;
    expect(runtime.state.plugins[0].error).toBe("plugins.loadFailed");
    expect(mocks.disposeModule).toHaveBeenCalledOnce();
  });

  it.each([false, true])(
    "receives an update offer without restarting the current plugin (poll in flight: %s)",
    async (polling) => {
      const { runtime } = setup();
      await runtime.ready;
      const host = hosts.get("demo");
      expect(host).toBeDefined();
      const previous = polling ? runtime.synchronizeInventory() : undefined;
      const native = mocks.invoke.getMockImplementation()!;
      mocks.invoke.mockImplementation(async (command, args) => {
        if (command !== "plugin_runtime" || args.request.operation !== "list")
          return native(command, args);
        expect(args.request.knownRevision).toBeUndefined();
        return {
          ...(await native(command, args)),
          offers: { demo: { revision: "r2", suggested: true } },
        };
      });
      const callback = mocks.listen.mock.calls.find(
        ([name]) => name === "plugin-executor-updated",
      )![1] as (event: { payload: unknown }) => void;
      callback({
        payload: { scope: "scope", pluginIds: ["demo"], inventoryOnly: true },
      });
      if (previous) {
        await previous;
        await runtime.synchronizeInventory();
      }
      await vi.waitFor(() =>
        expect(runtime.state.plugins[0].offer?.revision).toBe("r2"),
      );
      expect(hosts.get("demo")).toBe(host);
      expect(mocks.disposeModule).not.toHaveBeenCalled();
    },
  );

  it("refreshes published projections only for the current workspace without navigation", async () => {
    const { runtime, coordinator } = setup();
    await runtime.ready;
    const callback = mocks.listen.mock.calls.find(
      ([name]) => name === "plugin-executor-updated",
    )![1] as (event: {
      payload: { scope: string; pluginIds: string[] };
    }) => void;
    const calls = mocks.invoke.mock.calls.length;
    callback({ payload: { scope: "other", pluginIds: ["demo"] } });
    expect(mocks.invoke).toHaveBeenCalledTimes(calls);
    definitions[0].revision = "r2";
    definitions[0].generation = 8;
    definitions[0].tools = [{ ...descriptor, description: "Updated" }];
    callback({ payload: { scope: "scope", pluginIds: ["demo"] } });
    await vi.waitFor(() =>
      expect(runtime.getToolDescriptors()[0].description).toBe("Updated"),
    );
    expect(coordinator.open).not.toHaveBeenCalled();
    expect(coordinator.reveal).not.toHaveBeenCalled();
    runtime.dispose();
    expect(mocks.unlisten).toHaveBeenCalledOnce();
    const stopped = mocks.invoke.mock.calls.length;
    callback({ payload: { scope: "scope", pluginIds: ["demo"] } });
    expect(mocks.invoke).toHaveBeenCalledTimes(stopped);
  });

  it("reconciles an unrelated revision observed during a group refresh", async () => {
    definitions = [definition(), definition("other")];
    const { runtime } = setup();
    await runtime.ready;
    definitions[1].revision = "r2";
    definitions[1].generation = 8;
    await runtime.refreshGroup(["demo"]);
    mocks.invoke.mockClear();
    await runtime.synchronizeInventory();
    expect(mocks.invoke).toHaveBeenNthCalledWith(
      1,
      "plugin_runtime",
      expect.objectContaining({ request: { operation: "list" } }),
    );
    expect(
      runtime.state.plugins.find((plugin) => plugin.id === "other")?.revision,
    ).toBe("r2");
    runtime.dispose();
  });

  it("keeps failed publication local and retries the unconfirmed inventory on reconciliation", async () => {
    const { runtime } = setup();
    await runtime.ready;
    const confirmed = runtime.state.plugins;
    definitions[0].revision = "r2";
    definitions[0].generation = 8;
    definitions[0].tools = [{ ...descriptor, description: "Updated" }];
    mocks.importModule.mockRejectedValueOnce(
      new Error("Synthetic import failure"),
    );
    await expect(runtime.refreshGroup(["demo"])).rejects.toThrow(
      "plugins.loadFailed",
    );
    expect(runtime.state.status).toBe("ready");
    expect(runtime.state.error).toBeNull();
    expect(runtime.state.actionError).toBe("plugins.loadFailed");
    expect(runtime.state.plugins).toBe(confirmed);
    await runtime.synchronizeInventory();
    expect(runtime.state.error).toBeNull();
    expect(runtime.state.actionError).toBeNull();
    expect(runtime.state.plugins[0].revision).toBe("r2");
    expect(runtime.getToolDescriptors()[0].description).toBe("Updated");
  });

  it("unsubscribes if disposal precedes publication listener registration", async () => {
    let finish!: (stop: () => void) => void;
    mocks.listen.mockImplementation(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    );
    const { runtime } = setup();
    runtime.dispose();
    finish(mocks.unlisten);
    await runtime.ready;
    expect(mocks.unlisten).toHaveBeenCalledOnce();
    expect(mocks.importModule).not.toHaveBeenCalled();
  });

  it("returns independent descriptor snapshots", async () => {
    const { runtime } = setup();
    await runtime.ready;
    runtime.getToolDescriptors()[0].parameters.type = "string";
    expect(runtime.getToolDescriptors()[0].parameters.type).toBe("object");
  });
});
