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
runInNewContext(
  await readFile(
    new URL(
      "../app/src-tauri/tests/support/sync-smoke-pair.js",
      import.meta.url,
    ),
    "utf8",
  ),
  { window },
);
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
