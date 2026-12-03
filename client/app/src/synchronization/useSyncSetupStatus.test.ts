import { flushPromises } from "@vue/test-utils";
import { effectScope, ref } from "vue";
import { expect, test, vi } from "vitest";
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
  native.invoke.mockReset();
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
    native.invoke.mockImplementation(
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
    native.invoke.mockResolvedValue({ kind: "status", status: "local" });
    await flushPromises();
    workspace.value = "second";
    await flushPromises();
    reply({
      kind: "status",
      status: "pending",
      transfer: { state: "working" },
    });
    event("workspace-sync-published", "first");
    await flushPromises();
    expect(sync.value).toEqual({ status: "local", transfer: null });
    enabled.value = false;
    await flushPromises();
    event("workspace-sync-published", "second");
    expect(sync.value).toBeNull();
  } finally {
    scope.stop();
  }
});
