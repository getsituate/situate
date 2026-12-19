import { flushPromises } from "@vue/test-utils";
import { effectScope, ref } from "vue";
import { expect, test, vi } from "vitest";
import { exchangeChanged, type ExchangeStatus } from "./exchange-status";
import { useSyncSetupStatus } from "./useSyncSetupStatus";

const native = vi.hoisted(() => ({
  listen: vi.fn(),
  invoke: vi.fn(),
  enabled: vi.fn(),
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: native.listen }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: native.invoke }));
vi.mock("./pilot", () => ({
  useSyncPilot: () => ({ enabled: native.enabled() }),
}));

function start() {
  const enabled = ref(true);
  native.enabled.mockReturnValue(enabled);
  native.invoke.mockReset().mockResolvedValue(null);
  native.listen.mockReset();
  const events = new Map<string, (event: { payload: unknown }) => void>();
  native.listen.mockImplementation(
    async (name: string, handler: (event: { payload: unknown }) => void) => {
      events.set(name, handler);
      return () => {
        if (events.get(name) === handler) events.delete(name);
      };
    },
  );
  const workspace = ref("first");
  const scope = effectScope();
  const { sync } = scope.run(() =>
    useSyncSetupStatus(
      () => workspace.value,
      () => false,
    ),
  )!;
  const event = (name: string, payload: unknown) =>
    events.get(name)?.({ payload });
  return { enabled, event, scope, sync, workspace };
}

test("uses current native progress if the initial read completes later", async () => {
  const { event, scope, sync } = start();
  try {
    let reply!: (value: unknown) => void;
    native.invoke.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          reply = resolve;
        }),
    );
    await flushPromises();
    const transfer = {
      state: "working",
      progress: { uploaded: 12, total: 14 },
    };
    event("workspace-sync-transfer", { scope: "first", transfer });
    event("workspace-sync-transfer", { scope: "not-first", transfer: null });
    reply({ kind: "status", status: "local" });
    await flushPromises();
    expect(sync.value).toEqual({ status: "pending", transfer });
  } finally {
    scope.stop();
  }
});

const paused: ExchangeStatus = {
  bindingId: "paused-binding",
  phase: "paused",
  checkId: null,
  lastIntegratedAt: 123,
  knownPending: false,
};

function deferred() {
  let resolve!: (value: unknown) => void;
  const promise = new Promise((complete) => {
    resolve = complete;
  });
  return { promise, resolve };
}

function runtimeReads() {
  return native.invoke.mock.calls.filter(
    ([command]) => command === "workspace_sync_runtime",
  );
}

test.each(["absent", "rejected"])(
  "uses the paused native task when setup status is %s without polling",
  async (setup) => {
    const { scope, sync } = start();
    vi.useFakeTimers({ toFake: ["setTimeout", "setInterval"] });
    try {
      if (setup === "rejected")
        native.invoke.mockRejectedValueOnce("unavailable");
      else
        native.invoke.mockResolvedValueOnce({ kind: "status", status: null });
      native.invoke.mockResolvedValueOnce({ scope: "first", status: paused });
      await flushPromises();
      expect(sync.value).toEqual({
        status: "linked",
        transfer: null,
        exchange: paused,
      });
      await vi.advanceTimersByTimeAsync(60_000);
      expect(runtimeReads()).toEqual([
        [
          "workspace_sync_runtime",
          { scope: "first", request: { action: "status" } },
        ],
      ]);
    } finally {
      scope.stop();
      vi.useRealTimers();
    }
  },
);

test("retains a paused event over late setup and earlier runtime reads", async () => {
  const { event, scope, sync } = start();
  const setup = deferred();
  const runtime = deferred();
  try {
    native.invoke
      .mockReturnValueOnce(setup.promise)
      .mockReturnValueOnce(runtime.promise);
    await flushPromises();
    event(exchangeChanged, { scope: "first", status: paused });
    setup.resolve({
      kind: "status",
      status: "pending",
      transfer: { state: "working" },
    });
    runtime.resolve({
      scope: "first",
      status: { ...paused, phase: "checking" },
    });
    await flushPromises();
    expect(sync.value).toEqual({
      status: "linked",
      transfer: null,
      exchange: paused,
    });
    expect(runtimeReads()).toHaveLength(1);
  } finally {
    scope.stop();
  }
});

test("a runtime observation cannot stand in for the first-upload publication event", async () => {
  const { event, scope, sync } = start();
  const transfer = { state: "working", progress: { uploaded: 12, total: 14 } };
  try {
    native.invoke
      .mockResolvedValueOnce({ kind: "status", status: "pending", transfer })
      .mockResolvedValueOnce({ scope: "first", status: null });
    await flushPromises();
    event(exchangeChanged, { scope: "another", status: paused });
    expect(sync.value).toEqual({ status: "pending", transfer });
    expect(runtimeReads()).toHaveLength(1);

    native.invoke.mockResolvedValueOnce({ scope: "first", status: paused });
    event("workspace-sync-published", "first");
    await flushPromises();
    expect(sync.value).toEqual({
      status: "published",
      transfer: null,
      exchange: paused,
    });
    expect(runtimeReads()).toHaveLength(2);
  } finally {
    scope.stop();
  }
});

test("ignores late runtime events from a connection no longer in use", async () => {
  const { event, scope, sync } = start();
  const previous = { bindingId: paused.bindingId, reason: "serviceChanged" };
  try {
    native.invoke
      .mockResolvedValueOnce({
        kind: "status",
        status: "previousUnavailable",
        previous,
      })
      .mockResolvedValueOnce({ scope: "first", status: paused });
    await flushPromises();
    expect(sync.value).toEqual({
      status: "previousUnavailable",
      transfer: null,
      previous,
    });

    native.invoke.mockResolvedValueOnce({
      kind: "status",
      status: "localAfterPrevious",
    });
    event("workspace-sync-connection-changed", "first");
    await flushPromises();
    event(exchangeChanged, { scope: "first", status: paused });
    event("workspace-sync-published", "first");
    expect(sync.value).toEqual({
      status: "localAfterPrevious",
      transfer: null,
      previous,
    });

    const newStatus = {
      ...paused,
      bindingId: "new-binding",
      phase: "checking",
    };
    event(exchangeChanged, { scope: "first", status: newStatus });
    expect(sync.value).toMatchObject({ status: "linked", exchange: newStatus });
  } finally {
    scope.stop();
  }
});

test("keeps a successor connection over a late local-use status for its predecessor", async () => {
  const { event, scope, sync } = start();
  try {
    native.invoke
      .mockResolvedValueOnce({
        kind: "status",
        status: "previousUnavailable",
        previous: { bindingId: paused.bindingId, reason: "serviceChanged" },
      })
      .mockResolvedValueOnce({ scope: "first", status: null });
    await flushPromises();

    const retired = deferred();
    native.invoke.mockReturnValueOnce(retired.promise);
    event("workspace-sync-connection-changed", "first");
    const successor = { ...paused, bindingId: "successor", phase: "quiet" };
    event(exchangeChanged, { scope: "first", status: successor });
    retired.resolve({ kind: "status", status: "localAfterPrevious" });
    await flushPromises();
    event(exchangeChanged, { scope: "first", status: paused });

    expect(sync.value).toMatchObject({ status: "linked", exchange: successor });
  } finally {
    scope.stop();
  }
});

test("a workspace switch and opt-out discard prior status", async () => {
  const { enabled, event, scope, sync, workspace } = start();
  try {
    let reply!: (value: unknown) => void;
    native.invoke.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          reply = resolve;
        }),
    );
    const firstRuntime = deferred();
    const secondRuntime = deferred();
    native.invoke
      .mockReturnValueOnce(firstRuntime.promise)
      .mockResolvedValueOnce({ kind: "status", status: "local" })
      .mockReturnValueOnce(secondRuntime.promise);
    await flushPromises();
    workspace.value = "second";
    await flushPromises();
    reply({
      kind: "status",
      status: "pending",
      transfer: { state: "working" },
    });
    firstRuntime.resolve({ scope: "first", status: paused });
    event("workspace-sync-published", "first");
    event(exchangeChanged, { scope: "first", status: paused });
    await flushPromises();
    expect(sync.value).toEqual({ status: "local", transfer: null });
    secondRuntime.resolve({ scope: "second", status: paused });
    await flushPromises();
    expect(sync.value?.exchange).toEqual(paused);
    enabled.value = false;
    await flushPromises();
    event("workspace-sync-published", "second");
    expect(sync.value).toBeNull();
  } finally {
    scope.stop();
  }
});
