import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import {
  existsSync,
  linkSync,
  mkdirSync,
  mkdtempSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import {
  BUNDLE,
  fingerprintApp,
  identifyContainers,
  recoverSimulator,
  registeredSimulator,
  registerSimulator,
  simulatorJournal,
} from "./native-ios-lease.mjs";
import { claimContainer, prepareManagedSimulator } from "./test-native-ios.mjs";

function fixture(t) {
  const home = mkdtempSync(join(tmpdir(), "situate-simulator-journal-"));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  const simulatorId = randomUUID().toUpperCase();
  const runId = randomUUID();
  assert.equal(registeredSimulator(home), null);
  registerSimulator(simulatorId, home);
  const journal = simulatorJournal(simulatorId, home);
  const data = join(home, randomUUID());
  const bundle = join(home, randomUUID());
  const app = join(bundle, "Situate Smoke.app");
  mkdirSync(data);
  mkdirSync(app, { recursive: true });
  writeFileSync(join(app, "Situate Smoke"), "loader");
  const debug = join(app, "Situate Smoke.debug.dylib");
  writeFileSync(debug, "the smoke executable");
  const inventory = { data: [data], bundle: [bundle] };
  const installing = {
    version: 1,
    bundleId: BUNDLE,
    simulatorId,
    runId,
    supervisor: "a".repeat(64),
    artifact: fingerprintApp(app, "Situate Smoke"),
    phase: "installing",
    containers: null,
  };
  const empty = { data: [], bundle: [] };
  const actions = [];
  const recover = (overrides = {}) =>
    recoverSimulator({
      journal: simulatorJournal(simulatorId, home),
      inspect: async () => recover.inventory,
      async clearKeys(record, container) {
        assert.equal(record.runId, runId);
        assert.equal(container, data);
        actions.push("keys");
      },
      async uninstall() {
        assert.equal(journal.read().phase, "keys-cleared");
        actions.push("uninstall");
        recover.inventory = empty;
      },
      ...overrides,
    });
  recover.inventory = inventory;
  function running() {
    claimContainer(data, runId);
    journal.write({
      ...installing,
      containers: identifyContainers(inventory),
      phase: "running",
    });
  }
  return {
    home,
    simulatorId,
    journal,
    recover,
    installing,
    running,
    actions,
    empty,
    debug,
    data,
  };
}

test("registration persists across callers and does not replace a different simulator", (t) => {
  const { home, simulatorId } = fixture(t);
  registerSimulator(simulatorId, home);
  assert.throws(
    () => registerSimulator(randomUUID().toUpperCase(), home),
    /different.*already registered/,
  );
  assert.equal(registeredSimulator(home), simulatorId);
});

function interruptPublication(publish, expression, ...args) {
  const interruptLink = `
    import fs from "node:fs";
    import { syncBuiltinESMExports } from "node:module";
    const linkSync = fs.linkSync;
    fs.linkSync = (source, destination) => {
      if (${publish}) linkSync(source, destination);
      process.kill(process.pid, "SIGKILL");
    };
    syncBuiltinESMExports();
  `;
  const result = spawnSync(
    process.execPath,
    [
      "--import",
      `data:text/javascript,${encodeURIComponent(interruptLink)}`,
      "--input-type=module",
      "-e",
      expression,
      ...args,
    ],
    { timeout: 5000 },
  );
  assert.equal(result.signal, "SIGKILL", result.stderr?.toString());
}

for (const published of [false, true]) {
  test(`registration remains retryable after interruption ${published ? "after" : "before"} publication`, (t) => {
    const home = mkdtempSync(join(tmpdir(), "situate-simulator-enrollment-"));
    t.after(() => rmSync(home, { recursive: true, force: true }));
    const simulatorId = randomUUID().toUpperCase();
    interruptPublication(
      published,
      `
      import { registerSimulator } from ${JSON.stringify(new URL("./native-ios-lease.mjs", import.meta.url).href)};
      registerSimulator(process.argv[2], process.argv[1]);
    `,
      home,
      simulatorId,
    );
    assert.equal(registeredSimulator(home), published ? simulatorId : null);
    registerSimulator(simulatorId, home);
    assert.equal(registeredSimulator(home), simulatorId);
  });
}

test("unknown or partially installed smoke apps block recovery without mutation", async (t) => {
  const { recover, journal, installing, actions, data } = fixture(t);
  await assert.rejects(recover(), /unowned smoke app/);
  assert.deepEqual(actions, []);
  journal.write(installing);
  recover.inventory = { data: [data], bundle: [] };
  await assert.rejects(recover(), /verifiable app and data container/);
  assert.deepEqual(actions, []);
  assert.deepEqual(journal.read(), installing);
});

test("recovers an install that stopped before launch without touching the keychain", async (t) => {
  const { recover, journal, installing, actions, empty } = fixture(t);
  journal.write(installing);
  recover.inventory = empty;
  await recover();
  assert.equal(journal.read(), null);
  assert.deepEqual(actions, []);
});

for (const published of [false, true]) {
  test(`recovers an installation interrupted ${published ? "after" : "before"} publishing its owner marker`, async (t) => {
    const { recover, journal, installing, actions, data } = fixture(t);
    journal.write(installing);
    interruptPublication(
      published,
      `
      import { claimContainer } from ${JSON.stringify(new URL("./test-native-ios.mjs", import.meta.url).href)};
      claimContainer(process.argv[1], process.argv[2]);
    `,
      data,
      installing.runId,
    );
    assert.equal(existsSync(join(data, ".native-ios-smoke-owner")), published);
    await recover();
    assert.deepEqual(actions, ["uninstall"]);
    assert.equal(journal.read(), null);
  });
}

test("refuses recovery when the owner marker has an unrelated hard link", async (t) => {
  const { recover, journal, installing, actions, data, running } = fixture(t);
  running();
  const owner = join(data, ".native-ios-smoke-owner");
  linkSync(owner, join(data, "unrelated"));
  await assert.rejects(recover(), /state file is unsafe/);
  assert.deepEqual(actions, []);
  assert.equal(journal.read().runId, installing.runId);
});

test("retries key cleanup after interruption without uninstalling the only copy of the inventory", async (t) => {
  const { recover, journal, running, actions } = fixture(t);
  running();
  await assert.rejects(
    recover({
      clearKeys: async () => {
        throw new Error("interrupted");
      },
    }),
    /interrupted/,
  );
  assert.equal(journal.read().phase, "running");
  assert.deepEqual(actions, []);
  await recover();
  assert.deepEqual(actions, ["keys", "uninstall"]);
  assert.equal(journal.read(), null);
});

test("uninstall can resume after the previous run already cleared keys", async (t) => {
  const { recover, journal, running, actions } = fixture(t);
  running();
  await assert.rejects(
    recover({
      uninstall: async () => {
        throw new Error("interrupted");
      },
    }),
    /interrupted/,
  );
  assert.equal(journal.read().phase, "keys-cleared");
  await recover();
  assert.deepEqual(actions, ["keys", "uninstall"]);
});

test("recovers when uninstall finished but the journal survived", async (t) => {
  const { recover, journal, running, actions, empty } = fixture(t);
  running();
  await assert.rejects(
    recover({
      uninstall: async () => {
        recover.inventory = empty;
        throw new Error("interrupted");
      },
    }),
    /interrupted/,
  );
  assert.equal(journal.read().phase, "keys-cleared");
  await recover();
  assert.deepEqual(actions, ["keys"]);
  assert.equal(journal.read(), null);
});

test("rejects a replaced debug executable even when its loader is unchanged", async (t) => {
  const { recover, actions, running, debug } = fixture(t);
  running();
  writeFileSync(debug, "unrelated executable");
  await assert.rejects(recover(), /match the recorded executable/);
  assert.deepEqual(actions, []);
});

test("a running record cannot treat a missing app as proof its keys were cleared", async (t) => {
  const { recover, journal, running, empty, actions } = fixture(t);
  running();
  recover.inventory = empty;
  await assert.rejects(recover(), /verifiable app and data container/);
  assert.equal(journal.read().phase, "running");
  assert.deepEqual(actions, []);
});

test("a changed container after key cleanup never authorizes uninstall", async (t) => {
  const { recover, journal, running, actions } = fixture(t);
  running();
  await assert.rejects(
    recover({
      clearKeys: async () => {
        recover.inventory = { ...recover.inventory, bundle: [randomUUID()] };
      },
    }),
    /changed before uninstall/,
  );
  assert.equal(journal.read().phase, "keys-cleared");
  assert.deepEqual(actions, []);
});

test("the controller waits for the old app to confirm key cleanup before uninstalling its exact bundle", async (t) => {
  const { recover, journal, running, empty, simulatorId, installing } =
    fixture(t);
  running();
  const calls = [];
  let keysDeleted = false;
  const apple = {
    async call(name, args) {
      if (name === "list_sims") {
        return {
          structuredContent: {
            data: {
              simulators: [
                {
                  simulatorId,
                  isAvailable: true,
                  runtime: "iOS 26.5",
                  state: "Booted",
                },
              ],
            },
          },
        };
      }
      calls.push(name);
      assert.equal(args.simulatorId, simulatorId);
      assert.equal(args.bundleId, BUNDLE);
      if (name === "stop_app_sim") return;
      assert.equal(name, "launch_app_sim");
      assert.equal(args.env.SITUATE_NATIVE_IOS_RUN_ID, installing.runId);
      assert.equal(args.env.SITUATE_NATIVE_IOS_PHASE, "cleanup");
      const response = await fetch(
        args.env.SITUATE_NATIVE_IOS_PROVIDER.replace(
          "/v1/responses",
          "/report",
        ),
        {
          method: "POST",
          headers: {
            authorization: `Bearer ${args.env.SITUATE_NATIVE_IOS_TOKEN}`,
          },
          body: JSON.stringify({
            version: 1,
            runId: installing.runId,
            phase: "cleanup",
            launchId: args.env.SITUATE_NATIVE_IOS_LAUNCH_ID,
            qualification: "debug",
            passed: true,
            keysDeleted,
            supervisorSha256: installing.supervisor,
          }),
        },
      );
      assert.equal(response.status, 200);
    },
  };
  const recoverThroughController = () =>
    prepareManagedSimulator({
      apple,
      simulatorId,
      journal,
      inspect: async () => recover.inventory,
      environment: {},
      signal: AbortSignal.timeout(5000),
      async execute(command, arguments_) {
        assert.equal(command, "/usr/bin/xcrun");
        assert.deepEqual(arguments_, [
          "simctl",
          "uninstall",
          simulatorId,
          BUNDLE,
        ]);
        assert.equal(journal.read().phase, "keys-cleared");
        calls.push("uninstall");
        recover.inventory = empty;
      },
    });
  await assert.rejects(recoverThroughController(), /could not be cleaned/);
  assert.deepEqual(calls, ["launch_app_sim", "stop_app_sim"]);
  assert.equal(journal.read().phase, "running");
  keysDeleted = true;
  await recoverThroughController();
  assert.deepEqual(calls.slice(2), [
    "launch_app_sim",
    "stop_app_sim",
    "uninstall",
  ]);
  assert.equal(journal.read(), null);
});

test("a corrupt or symlinked journal never authorizes recovery", async (t) => {
  const { recover, home, simulatorId, running, actions } = fixture(t);
  running();
  const path = join(
    home,
    ".situate-coordination",
    "ios-simulator",
    `${simulatorId}.json`,
  );
  writeFileSync(path, "null");
  await assert.rejects(recover(), /state file is invalid/);
  rmSync(path);
  symlinkSync(join(home, "unrelated.json"), path);
  await assert.rejects(recover(), { code: "ELOOP" });
  assert.deepEqual(actions, []);
});
