import { describe, expect, it } from "vitest";
import {
  linkedRemote,
  personalAccount,
  syncedWorkspaces,
  type SyncAction,
} from "../synchronization/model";
import {
  createSimulation,
  reduceSimulation,
  scenarios,
  type Command,
  type Simulation,
} from "./simulation";

function step(state: Simulation, ...commands: Command[]): Simulation {
  return commands.reduce(reduceSimulation, state);
}
const open: Command = {
  type: "action",
  operation: { request: "open-1", action: "open", id: "sample-1" },
};

describe("synchronization uploads", () => {
  const id = "sample-1";
  const advance = (remoteId: string): Command => ({
    type: "sync-transfer-step",
    id,
    remoteId,
    completedAt: 123,
  });

  it("resumes an interrupted upload without replacing an already available copy", () => {
    const paused = createSimulation("sync-working-upload-interrupted");
    const link = linkedRemote(paused.sync, id)!;
    const previousSync = paused.sync.lastSyncedAt[id];
    const tick = advance(link.id);
    const stillPaused = step(paused, tick);
    expect(stillPaused.sync.statuses[id]).toBe("offline");
    expect(linkedRemote(stillPaused.sync, id)?.upload).toEqual({
      uploadedMegabytes: 240,
      totalMegabytes: 640,
    });
    expect(syncedWorkspaces(stillPaused.sync, link.account)).toContainEqual(
      linkedRemote(stillPaused.sync, id),
    );
    expect(stillPaused.sync.lastSyncedAt[id]).toBe(previousSync);

    const resumed = step(stillPaused, {
      type: "sync-status",
      id,
      status: "sending",
    });
    expect(linkedRemote(resumed.sync, id)?.upload?.uploadedMegabytes).toBe(240);
    const next = step(resumed, tick);
    expect(linkedRemote(next.sync, id)?.upload?.uploadedMegabytes).toBe(320);
    expect(next.sync.lastSyncedAt[id]).toBe(previousSync);
    const done = step(next, tick, tick, tick, tick);
    expect(linkedRemote(done.sync, id)?.upload).toBeUndefined();
    expect(done.sync.lastSyncedAt[id]).toBe(123);
    expect(done.sync.statuses[id]).toBe("idle");
  });

  it.each(["superseded", "signed out"])(
    "closes a pending local copy without waiting when its binding is %s",
    (binding) => {
      const state = createSimulation("sync-working-conflict");
      const previousCopy = linkedRemote(state.sync, id)!;
      if (binding === "superseded") {
        state.sync.remotes = state.sync.remotes.filter(
          (copy) => copy.id !== previousCopy.id,
        );
        state.sync.remotes.push({ ...previousCopy, id: "sync-copy-10" });
        state.sync.supersededCopies.push(previousCopy.id);
      } else {
        state.sync.sessions = state.sync.sessions.filter(
          (session) =>
            session.registration !== "local" ||
            session.account !== previousCopy.account,
        );
      }
      const close: Command = {
        type: "action",
        operation: { request: "close-sync-copy", action: "close", id },
      };
      const closed = step(state, close);
      expect(closed.syncClose).toBeNull();
      expect(closed.completion).toEqual({
        request: "close-sync-copy",
        ok: true,
      });
      expect(closed.snapshot.open).toEqual([]);
      expect(closed.snapshot.known).toEqual(state.snapshot.known);
      expect(closed.sync).toEqual(state.sync);
    },
  );

  it("publishes a newly linked copy only after its upload completes", () => {
    const initial = step(
      createSimulation("sync-settings-signed-in"),
      { type: "sync-action", action: { type: "setup" } },
      {
        type: "sync-action",
        action: { type: "choose-account", email: personalAccount },
      },
      { type: "sync-action", action: { type: "key-saved" } },
    );
    const link = linkedRemote(initial.sync, id)!;
    const tick = advance(link.id);
    expect(link.upload).toEqual({ uploadedMegabytes: 0, totalMegabytes: 640 });
    const sending = step(initial, tick, tick, tick, tick, tick, tick, tick);
    expect(linkedRemote(sending.sync, id)?.upload?.uploadedMegabytes).toBe(560);
    expect(sending.sync.lastSyncedAt[id]).toBeUndefined();
    expect(syncedWorkspaces(sending.sync, link.account)).not.toContainEqual(
      linkedRemote(sending.sync, id),
    );
    const done = step(sending, tick);
    expect(syncedWorkspaces(done.sync, link.account)).toContainEqual(
      linkedRemote(done.sync, id),
    );
    expect(linkedRemote(done.sync, id)?.upload).toBeUndefined();
  });
});

describe("synchronization restarts", () => {
  const sync = (action: SyncAction): Command => ({
    type: "sync-action",
    action,
  });

  const leave: Record<string, Command> = {
    "closing the workspace": {
      type: "action",
      operation: { request: "close-1", action: "close", id: "sample-1" },
    },
    "opening another workspace": {
      type: "action",
      operation: { request: "switch-1", action: "open", id: "sample-2" },
    },
    "navigating away from Synchronization": {
      type: "tabs",
      action: { type: "navigate", view: "settings:appearance" },
    },
    "showing the workspace picker": { type: "entry", visible: true },
  };

  it.each(Object.keys(leave))(
    "discards staged work on %s and ignores queued commands",
    (reason) => {
      const saving = step(
        createSimulation("sync-settings-disconnected-copy"),
        sync({ type: "reconnect" }),
        sync({ type: "choose-account", email: personalAccount }),
        sync({ type: "choose-workspace", id: "sample-1" }),
        sync({ type: "recovery-options" }),
        sync({ type: "restart" }),
        sync({ type: "restart" }),
      );
      expect(saving.synchronization?.step).toBe("restart-key");
      const key = saving.synchronization!.restart!.key;
      const start = sync({ type: "start-restart-upload", key });
      const tick = sync({ type: "restart-upload-step", key, now: 1_000 });
      const verify = sync({
        type: "verify-restart-code",
        key,
        code: "710001",
        now: 2_000,
      });
      const publish = sync({ type: "publish-restart", key, now: 3_000 });
      const uploading = step(saving, start, ...Array<Command>(7).fill(tick));
      const verifying = step(uploading, tick);
      const confirming = step(verifying, verify);
      expect(uploading.synchronization?.restart?.upload.uploadedMegabytes).toBe(
        560,
      );
      expect(verifying.synchronization?.step).toBe("restart-code");
      expect(confirming.synchronization?.step).toBe("restart-replace");

      for (const [before, queued] of [
        [saving, start],
        [uploading, tick],
        [verifying, verify],
        [confirming, publish],
      ] as const) {
        const left = step(before, leave[reason]!);
        expect(left.synchronization?.restart).toBeUndefined();
        expect(left.sync).toEqual(before.sync);
        const late = step(left, queued);
        expect(late.synchronization).toEqual(left.synchronization);
        expect(late.sync).toEqual(left.sync);
        const returned = step(
          late,
          open,
          { type: "sync-open", mode: "settings" },
          queued,
        );
        expect(returned.synchronization?.step).toBe("overview");
        expect(returned.sync).toEqual(before.sync);
      }
    },
  );
});

describe("design scenarios", () => {
  it.each(scenarios)(
    "creates an independent, coherent $id scenario",
    ({ id }) => {
      const state = createSimulation(id);
      const before = JSON.stringify(state);
      const second = createSimulation(id);
      second.snapshot.known.length = 0;
      expect(JSON.stringify(state)).toBe(before);
      expect(
        state.snapshot.current === null ||
          state.snapshot.open.some(
            (item) => item.id === state.snapshot.current?.id,
          ),
      ).toBe(true);
      expect(
        state.removingId === null ||
          state.snapshot.known.some((item) => item.id === state.removingId),
      ).toBe(true);
    },
  );

  it("holds an action until completion, then opens the actual workspace", () => {
    const initial = createSimulation();
    const waiting = step(initial, { type: "outcome", outcome: "wait" }, open);
    expect(initial.pending).toBeNull();
    expect(waiting.pending?.request).toBe("open-1");
    expect(waiting.snapshot.current).toBeNull();
    const done = step(waiting, { type: "finish", ok: true });
    expect(done.snapshot.current?.id).toBe("sample-1");
    expect(done.entryVisible).toBe(false);
    expect(done.completion).toEqual({ request: "open-1", ok: true });
    expect(done.pending).toBeNull();
  });

  it("fails without changing workspace data and permits a successful retry", () => {
    const state = createSimulation();
    const failed = step(state, { type: "outcome", outcome: "error" }, open);
    expect(failed.error).toContain("could not be opened");
    expect(failed.snapshot).toEqual(state.snapshot);
    expect(failed.completion?.ok).toBe(false);
    const retried = step(failed, { type: "outcome", outcome: "success" }, open);
    expect(retried.error).toBe("");
    expect(retried.snapshot.current?.id).toBe("sample-1");
  });

  it("invalidates in-flight actions on reset and ignores late completion", () => {
    const waiting = step(
      createSimulation(),
      { type: "outcome", outcome: "wait" },
      open,
    );
    const reset = step(
      waiting,
      { type: "reset" },
      { type: "finish", ok: true },
    );
    expect(reset.snapshot.current).toBeNull();
    expect(reset.pending).toBeNull();
    expect(reset.epoch).toBe(waiting.epoch + 1);
  });

  it("starts mobile setup at the creation form without the illustrated opening", () => {
    const mobile = createSimulation("first-entry", true);
    expect(mobile.firstEntry.step).toBe("create");
    expect(mobile.firstEntry.openingAvailable).toBe(false);
  });

  it("plays the workspace finale once before handing the mobile chat over", () => {
    const open = { type: "first-day", action: { type: "open" } } as const;
    const opening = step(
      createSimulation("first-day-context", true),
      { type: "first-day", action: { type: "brief", value: " Field notes " } },
      open,
    );
    expect(opening.feature).toBe("tabs");
    expect(opening.firstDay).toMatchObject({
      workspaceId: opening.snapshot.current?.id,
      brief: "Field notes",
      finale: { status: "playing", run: 1 },
    });
    const finished = step(
      opening,
      {
        type: "first-day",
        action: { type: "finale-finish" },
      },
      open,
    );
    expect(finished.firstDay?.finale).toMatchObject({ status: "done", run: 1 });
    expect(Object.values(finished.tabs.conversations)).toMatchObject([
      { draft: "", messages: [] },
    ]);
  });

  it("preserves platform on scenario changes and resets all transient settings", () => {
    const changed = step(
      createSimulation(),
      { type: "platform", mobile: true },
      { type: "outcome", outcome: "error" },
      { type: "scenario", scenario: "remove" },
    );
    expect(changed.snapshot.mobile).toBe(true);
    expect(changed.nextOutcome).toBe("success");
    expect(changed.removingId).toBe("sample-1");
  });

  it("preserves feature drafts across environment changes and resets them with the scenario", () => {
    const initial = createSimulation("navigation-draft");
    const changed = step(initial, {
      type: "navigation",
      state: {
        ...initial.navigation,
        tabs: initial.navigation.tabs.map((tab) => ({
          ...tab,
          draft: "Changed draft",
        })),
      },
    });
    const resized = step(
      changed,
      { type: "environment", state: { profile: "ios", keyboardOpen: true } },
      { type: "platform", mobile: true },
    );
    expect(resized.epoch).toBe(changed.epoch);
    expect(resized.navigation.tabs[0]?.draft).toBe("Changed draft");
    const reset = step(resized, { type: "reset" });
    expect(reset.environment).toEqual(resized.environment);
    expect(reset.navigation.tabs[0]?.draft).toBe(
      initial.navigation.tabs[0]?.draft,
    );
    expect(reset.epoch).toBe(resized.epoch + 1);
  });

  it("preserves AI drafts across platforms and keeps the current platform on AI updates and resets", () => {
    const initial = createSimulation("ai-chat-existing");
    const ai = structuredClone(initial.ai);
    ai.workspaces.Personal.draft = "Keep this message";
    const edited = step(initial, { type: "ai", state: ai });
    const mobile = step(
      edited,
      { type: "platform", mobile: true },
      { type: "environment", state: { profile: "ios", keyboardOpen: true } },
    );
    expect(mobile.ai.mobile).toBe(true);
    expect(mobile.ai.workspaces).toEqual(edited.ai.workspaces);
    expect(mobile.epoch).toBe(initial.epoch);
    expect(step(mobile, { type: "ai", state: ai }).ai.mobile).toBe(true);
    const reset = step(mobile, { type: "reset" });
    expect(reset.ai.mobile).toBe(true);
    expect(reset.ai.workspaces.Personal.draft).toBe(
      initial.ai.workspaces.Personal.draft,
    );
    expect(reset.environment).toEqual(mobile.environment);
    expect(reset.epoch).toBe(initial.epoch + 1);
  });

  it("keeps current/open workspace and failure references coherent after changing examples", () => {
    const state = step(createSimulation("workspace"), {
      type: "content",
      content: "long",
    });
    expect(state.snapshot.current?.name).toContain("community garden");
    expect(state.snapshot.open[0]).toEqual(state.snapshot.current);
    const empty = step(state, { type: "content", content: "empty" });
    expect(empty.snapshot.current).toBeNull();
    expect(empty.snapshot.open).toEqual([]);
    expect(empty.entryVisible).toBe(true);
    expect(
      step(createSimulation("remove"), { type: "content", content: "empty" })
        .removingId,
    ).toBeNull();
    expect(
      step(createSimulation("restore-error"), {
        type: "content",
        content: "empty",
      }).snapshot.failures,
    ).toEqual([]);
  });

  it("removes a listing without deleting its open session", () => {
    const state = step(createSimulation("workspace"), {
      type: "action",
      operation: { request: "remove-1", action: "remove", id: "sample-1" },
    });
    expect(state.snapshot.known.some((item) => item.id === "sample-1")).toBe(
      false,
    );
    expect(state.snapshot.current?.id).toBe("sample-1");
    expect(state.snapshot.open.some((item) => item.id === "sample-1")).toBe(
      true,
    );
  });

  it("creates example workspaces and closes the current session consistently", () => {
    const created = step(createSimulation("create"), {
      type: "action",
      operation: { request: "new-1", action: "create", name: "Book list" },
    });
    expect(created.snapshot.current?.name).toBe("Book list");
    expect(created.creating).toBe(false);
    const closed = step(created, {
      type: "action",
      operation: {
        request: "close-1",
        action: "close",
        id: created.snapshot.current!.id,
      },
    });
    expect(closed.snapshot.current).toBeNull();
    expect(closed.entryVisible).toBe(true);
  });

  it("can finish or fail startup without leaving an incoherent loading state", () => {
    const loading = createSimulation("startup");
    expect(step(loading, { type: "finish", ok: true }).snapshot.ready).toBe(
      true,
    );
    const failed = step(loading, { type: "finish", ok: false });
    expect(failed.snapshot.error).toContain("could not be opened");
    expect(failed.pending).toBeNull();
    const retried = step(failed, {
      type: "action",
      operation: { request: "retry", action: "reload" },
    });
    expect(retried.snapshot.error).toBeNull();
    expect(retried.snapshot.ready).toBe(true);
  });
});
