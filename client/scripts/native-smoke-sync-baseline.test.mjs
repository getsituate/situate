import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { runInNewContext } from "node:vm";

const window = {
  nativeSmokeWait: {
    wait: async (probe, message) => {
      for (let attempt = 0; attempt < 2; attempt++) {
        const result = await probe();
        if (result) return result;
      }
      throw new Error(message);
    },
  },
};
const source = await readFile(
  new URL("../app/src-tauri/tests/support/sync-smoke-pair.js", import.meta.url),
  "utf8",
);
runInNewContext(source, { window });
const { reopenBaseline, checkStoppedReopen } = window.syncSmokePair;
const observe = (sync, readTime) => {
  const stages = [];
  const record = async (stage) => {
    stages.push(stage);
  };
  return {
    stages,
    run: () => reopenBaseline({ sync, readTime, mark: record, report: record }),
  };
};

test("a pending native check cannot advance to the Settings timestamp check", async () => {
  const { stages, run } = observe(
    async () => ({
      phase: "quiet",
      knownPending: true,
      lastIntegratedAt: 1234,
    }),
    () => assert.fail("Settings timestamp read before synchronization settled"),
  );
  await assert.rejects(run(), /did not settle/);
  assert.deepEqual(stages, [
    "linked-baseline-native",
    "native-quiet-pending-true-has-time-true",
  ]);
});

test("the reopened Settings timestamp must still match the native quiet baseline exactly", async () => {
  const baseline = {
    phase: "quiet",
    knownPending: false,
    lastIntegratedAt: 1234,
  };
  for (const [rendered, datetime, matches] of [
    [true, "1970-01-01T00:00:01.234Z", true],
    [true, "1970-01-01T00:00:01.235Z", false],
    [false, null, false],
  ]) {
    const { stages, run } = observe(
      async () => baseline,
      () => ({ rendered, datetime }),
    );
    if (matches) assert.equal(await run(), baseline);
    else await assert.rejects(run(), /initial last-synced time/);
    assert.deepEqual(stages, [
      "linked-baseline-native",
      "native-quiet-pending-false-has-time-true",
      "linked-baseline-settings-time",
      `settings-time-rendered-${rendered}-matches-${matches}`,
    ]);
  }
});

test("paused native state does not substitute for the reopened Settings heading", async () => {
  for (const [surface, category] of [
    [
      { settings: true, linkedHeading: true, footer: true, linkedFooter: true },
      "settings-true-section-linked-footer-linked",
    ],
    [
      {
        settings: true,
        pendingSetupHeading: true,
        footer: true,
        pendingSetupFooter: true,
      },
      "settings-true-section-setup-pending-footer-setup-pending",
    ],
    [{}, "settings-false-section-other-footer-absent"],
  ]) {
    const stages = [];
    await assert.rejects(
      checkStoppedReopen({
        status: {
          phase: "paused",
          bindingId: "private binding",
          checkId: null,
        },
        binding: "private binding",
        readSurface: () => surface,
        report: async (stage) => {
          stages.push(stage);
        },
        heading: async (label) => {
          assert.equal(label, "Sync stopped on this device");
          assert.deepEqual(stages, [
            "native-paused-binding-matches-true-has-check-false",
            category,
          ]);
          throw new Error("Stopped heading missing");
        },
      }),
      /Stopped heading missing/,
    );
    assert.deepEqual(stages, [
      "native-paused-binding-matches-true-has-check-false",
      category,
    ]);
  }
});

test("the stopped reopen check reports a heading that appears after the initial snapshot", async () => {
  const stages = [];
  let pausedHeading = false;
  await checkStoppedReopen({
    status: { phase: "paused", bindingId: "private binding", checkId: null },
    binding: "private binding",
    readSurface: () => ({
      settings: true,
      pausedHeading,
      footer: true,
      pausedFooter: true,
    }),
    report: async (stage) => {
      stages.push(stage);
    },
    heading: async () => {
      pausedHeading = true;
    },
  });
  assert.deepEqual(stages, [
    "native-paused-binding-matches-true-has-check-false",
    "settings-true-section-other-footer-paused",
    "settings-true-section-paused-footer-paused",
  ]);
});

test("each device checks both branch anchors against the merged file and their respective renamed versions", async () => {
  const primary = "garden-plan.md";
  const copy = "garden-plan (Conflict copy).md";
  const freshId = "82901d28-121a-8f08-a0c5-406aad7c7c17";
  const task = (title, id) =>
    `---\nsituate-id: 'cd906f2c-d76e-4927-bb88-8ad0fa2b6101'\nowner: garden\n---\n\n- [ ] ${title} <!-- situate-task-id: ${id} -->\n[Task](situate:${id})\n`;
  const files = {
    "gate.md":
      "The garden gate opens at nine.\nBeds need mulch.\nSeedlings need shade.\nThe gate closes at eight.\n",
    [primary]: task("Plan winter beds", "83901d28-121a-4f08-a0c5-406aad7c7c17"),
    [copy]: task("Plan spring beds", freshId),
  };
  const [receiverGate, receiverTask, publisherGate, publisherTask] = [
    "a",
    "b",
    "c",
    "d",
  ].map((value) => value.repeat(40));
  const channel = {
    async request(field) {
      if (field === "receiverEdited") return `${receiverGate}:${receiverTask}`;
      assert.equal(field, "publisherEdited");
      return `${publisherGate}:${publisherTask}`;
    },
  };
  for (const scope of ["publishing-workspace", "restored-workspace"]) {
    const expected = new Map([
      [receiverGate, ["gate.md", "gate.md"]],
      [receiverTask, [primary, primary]],
      [publisherGate, ["gate.md", "gate.md"]],
      [publisherTask, ["review-plan.md", copy]],
    ]);
    const profile = {
      nativeSmokeWait: {
        async invoke(command, args) {
          if (command === "workspace_sync_runtime")
            return { scope, preservedFiles: [{ primary, copy }] };
          assert.equal(command, "files_request");
          const { workspaceId, operation, path, reference } = args.request;
          assert.equal(workspaceId, scope);
          let destination = path;
          if (operation === "resolveReference") {
            assert.equal(reference.kind, "live");
            assert.equal(reference.workspaceId, scope);
            const [sourcePath, target] = expected.get(reference.anchorRevision);
            assert.equal(reference.path, sourcePath);
            expected.delete(reference.anchorRevision);
            destination = target;
          } else {
            assert.equal(operation, "read");
          }
          assert.ok(Object.hasOwn(files, destination));
          return {
            status: "ok",
            document: {
              path: destination,
              version: { text: files[destination] },
            },
          };
        },
      },
    };
    runInNewContext(source, { window: profile });
    assert.equal(
      await profile.syncSmokePair.checkResolution(scope, channel, {
        notice: true,
        expectedId: freshId,
      }),
      freshId,
    );
    assert.equal(expected.size, 0);
  }
});

test("the probe does not report unknown phases or raw native errors", async () => {
  let first = true;
  const { stages, run } = observe(
    async () => {
      if (!first) throw new Error("private native failure");
      first = false;
      return {
        phase: "private phase",
        knownPending: false,
        lastIntegratedAt: null,
      };
    },
    () => assert.fail("Settings timestamp read after native failure"),
  );
  await assert.rejects(run());
  assert.deepEqual(stages, [
    "linked-baseline-native",
    "native-no-observed-phase-pending-false-has-time-false",
  ]);
});
