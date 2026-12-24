import assert from "node:assert/strict";
import { once } from "node:events";
import {
  chmod,
  mkdir,
  mkdtemp,
  readFile,
  realpath,
  rm,
  symlink,
  writeFile,
} from "node:fs/promises";
import { createConnection, createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { runInNewContext } from "node:vm";
import { operatorBridge } from "./hosted-vm-workspace-smoke.mjs";
import { syncForwardArguments } from "../../tools/native-vm.mjs";
import { parseSmokeOptions } from "./native-smoke-runtime.mjs";
import {
  readSyncHandoff,
  validateSyncHandoff,
} from "./native-smoke-sync-handoff.mjs";
import { loopbackRelay, syncWorkspaceSteps } from "./native-smoke-sync.mjs";
import {
  authorizationObservations,
  pairBridge,
  verifyPairResolution,
} from "./native-smoke-sync-pair.mjs";
import { readPackage, stagePackage } from "./native-vm-package.mjs";
import { main as nativeMain, runNative } from "./test-native.mjs";

const run = {
  id: "12345678-1234-4234-8234-123456789abc",
  root: "/Users/admin/.situate-test-runs/12345678-1234-4234-8234-123456789abc",
};
const parent = `/Users/admin/.situate-test-runs/.native-vm-owners/${run.id}`;
const sync = {
  apiPort: 34120,
  mailPort: 36148,
  namespace: "12".repeat(32),
  ca: (
    await readFile(
      new URL(
        "../../tools/dev-tui/tests/fixtures/sync-first-ca.b64",
        import.meta.url,
      ),
      "utf8",
    )
  ).trim(),
};

test("the native pairing script registers both device journeys", async () => {
  const source = await readFile(
    new URL(
      "../app/src-tauri/tests/support/sync-smoke-pair.js",
      import.meta.url,
    ),
    "utf8",
  );
  const window = { nativeSmokeWait: {} };
  runInNewContext(source, { window });
  assert.equal(typeof window.syncSmokePair.publisher, "function");
  assert.equal(typeof window.syncSmokePair.receiver, "function");
});

test("restore changes the new device preference only through the chooser", async () => {
  const script = await readFile(
    new URL("../app/src-tauri/tests/support/sync-smoke.js", import.meta.url),
    "utf8",
  );
  const actions = [];
  let enabled = false;
  let page = "chooser";
  const controls = () => {
    const labels = {
      chooser: ["Application actions"],
      menu: ["Experimental Features"],
      dialog: [
        enabled ? "Disable on this device" : "Enable on this device",
        "Close",
      ],
    };
    return labels[page].map((label) => ({
      getClientRects: () => [1],
      closest: () => null,
      getAttribute: () => label,
      querySelector: () => null,
      cloneNode: () => ({ textContent: label, querySelectorAll: () => [] }),
      click: () => {
        actions.push(label);
        if (label === "Application actions") page = "menu";
        else if (label === "Experimental Features") page = "dialog";
        else if (label === "Close") page = "chooser";
        else enabled = !enabled;
      },
    }));
  };
  const document = {
    querySelector: (selector) =>
      selector === ".workspace-entry" || selector === "dialog[open]"
        ? document
        : null,
    querySelectorAll: (selector) =>
      selector === "button"
        ? controls()
        : [
            {
              getClientRects: () => [1],
              closest: () => null,
              querySelector: () => null,
              cloneNode: () => ({
                textContent: "Experimental Features",
                querySelectorAll: () => [],
              }),
            },
          ],
  };
  let checkpoint;
  const window = {
    syncSmokeStep: "restore",
    nativeSmokeWait: {
      wait: async (condition) => {
        const result = await condition();
        assert.ok(result);
        return result;
      },
      invoke: async (method, args) => {
        if (method === "workspace_snapshot")
          return { ready: true, current: null };
        if (method === "sync_pilot_preference") {
          assert.equal(args, undefined);
          return enabled;
        }
        if (
          method === "smoke_progress" &&
          args.stage === "sync-restore-account"
        ) {
          checkpoint = actions.slice();
          throw new Error("End of chooser fixture");
        }
      },
    },
  };
  await runInNewContext(script, { window, document });
  assert.deepEqual(checkpoint, [
    "Application actions",
    "Experimental Features",
    "Enable on this device",
    "Disable on this device",
    "Enable on this device",
    "Close",
  ]);
  assert.equal(enabled, true);
});

test("the restarted receiver opens and later reopens the same remembered workspace", async () => {
  const [pair, script] = await Promise.all(
    ["sync-smoke-pair.js", "sync-smoke.js"].map((name) =>
      readFile(
        new URL(`../app/src-tauri/tests/support/${name}`, import.meta.url),
        "utf8",
      ),
    ),
  );
  const calls = [];
  const location = { name: "Paired garden", id: "original-binding-folder" };
  const window = {
    syncSmokeStep: "receiver-resume-chooser",
    nativeSmokeWait: {
      wait: (condition) => condition(),
      invoke: async (method, args) => {
        calls.push([method, args]);
        if (method === "workspace_snapshot")
          return {
            ready: true,
            current: null,
            open: [],
            known: [location],
          };
        if (method === "smoke_sync" && args.action === "pair-reopenPaused")
          return "1";
        return true;
      },
    },
  };
  runInNewContext(pair, { window });
  await runInNewContext(script, { window });
  const open = ["workspace_action", { action: "open", id: location.id }];
  assert.deepEqual(
    JSON.parse(
      JSON.stringify(
        calls.filter(
          ([method]) =>
            method === "workspace_action" ||
            method === "smoke_sync" ||
            method === "finish_smoke_test",
        ),
      ),
    ),
    [open, ["smoke_sync", { action: "pair-reopenPaused" }], open],
  );
});

async function temporary(t, path = tmpdir()) {
  const directory = await mkdtemp(join(path, "sync-vm-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  return directory;
}

const hostedFlag = "--sync-workspace-hosted";
const hostedSync = { ...sync, apiPort: 25443, hostedToken: "ab".repeat(32) };

test("only the hosted VM journey accepts the pinned loopback handoff", async (t) => {
  const directory = await temporary(t);
  const file = join(directory, "handoff.json");
  await writeFile(file, JSON.stringify(hostedSync), { mode: 0o600 });
  const options = {
    environment: { SITUATE_NATIVE_EXECUTOR: "vm" },
    transport: { nativeVmConfiguration: () => ({}) },
    local: () => assert.fail("host desktop"),
    remote: async (_, args, { sync }) => {
      assert.deepEqual(args, [hostedFlag]);
      assert.equal(parseSmokeOptions(args).syncOngoing, true);
      assert.deepEqual(sync, hostedSync);
      return 0;
    },
  };
  assert.equal(await nativeMain([hostedFlag, file], options), 0);
  await assert.rejects(
    nativeMain([hostedFlag, file], { ...options, environment: {} }),
    /explicit VM/,
  );
  await assert.rejects(
    nativeMain(["--sync-workspace-ongoing", file], options),
    /Invalid/,
  );
  for (const invalid of [
    sync,
    { ...hostedSync, apiPort: 443 },
    { ...hostedSync, hostedToken: "" },
    { ...hostedSync, code: "123456" },
  ])
    assert.throws(() => validateSyncHandoff(invalid, true), /Invalid/);
});

test(
  "the guest keeps the operator token out of coordinated phase arguments",
  {
    skip: process.platform !== "darwin",
  },
  async (t) => {
    const root = await temporary(t);
    let paired = false;
    await runNative([hostedFlag], {
      sync: hostedSync,
      environment: {},
      desktop: () => {},
      isolate: (execute) => execute({ root, owner: run.id, env: {} }),
      build: async () => "fixture",
      phase: async (_, { syncPair }) => {
        assert.deepEqual(JSON.parse(JSON.stringify(syncPair)), {
          root,
          owner: run.id,
          hosted: true,
        });
        assert.deepEqual(
          await readSyncHandoff(join(root, "hosted.json"), true),
          hostedSync,
        );
        paired = true;
      },
    });
    assert.ok(paired);
  },
);

test("operator input is authenticated, ordered, single-use and gated on readiness", async (t) => {
  const answers = ["001234", "987654", "resume"];
  let checks = 0;
  const bridge = await operatorBridge(
    hostedSync.hostedToken,
    "test@example.test",
    async () => {
      checks++;
    },
    async () => answers.shift(),
  );
  t.after(() => bridge.close());
  const post = (path, token = hostedSync.hostedToken) =>
    fetch(`http://127.0.0.1:${bridge.port}/${path}`, {
      method: "POST",
      headers: { Authorization: `Bearer ${token}` },
    });
  assert.equal((await post("email", "wrong")).status, 403);
  assert.equal(await (await post("email")).text(), "test@example.test");
  assert.equal((await post("receiver")).status, 403);
  assert.equal(await (await post("publisher")).text(), "001234");
  assert.equal((await post("publisher")).status, 403);
  assert.equal(await (await post("receiver")).text(), "987654");
  assert.equal(checks, 0);
  assert.equal(await (await post("upgrade")).text(), "ready");
  assert.equal(checks, 1);
  assert.equal((await post("upgrade")).status, 403);
});

test("a rejected code or failed readiness check stops the operator exchange without echoing input", async (t) => {
  for (const invalidCode of [true, false]) {
    const answers = [invalidCode ? "not-a-code" : "000001", "000002", "resume"];
    const bridge = await operatorBridge(
      hostedSync.hostedToken,
      "test@example.test",
      async () => {
        throw new Error("private readiness detail");
      },
      async () => answers.shift(),
    );
    t.after(() => bridge.close());
    const post = (path) =>
      fetch(`http://127.0.0.1:${bridge.port}/${path}`, {
        method: "POST",
        headers: { Authorization: `Bearer ${hostedSync.hostedToken}` },
      });
    await post("email");
    if (!invalidCode) {
      await post("publisher");
      await post("receiver");
    }
    const failed = await post(invalidCode ? "publisher" : "upgrade");
    assert.equal(failed.status, 400);
    assert.equal(await failed.text(), "");
    assert.equal((await post("receiver")).status, 403);
  }
});

const syncFlags = [
  "--sync-workspace",
  "--sync-workspace-ongoing",
  "--sync-workspace-reconnect",
  "--sync-workspace-quota",
  "--sync-workspace-authorization",
  "--sync-workspace-aging-small",
  "--sync-workspace-aging-chat",
  "--sync-workspace-aging-calibration",
  "--sync-workspace-aging-extreme",
  "--sync-workspace-aging-five-years",
  "--sync-workspace-restart",
  "--sync-workspace-copy-deletion",
  "--sync-workspace-account-deletion",
];

test("a quota journey uses a separate seed and restores the predecessor", () => {
  assert.deepEqual(syncWorkspaceSteps({ quota: true }), [
    "quota-setup",
    "quota-check",
    "quota-restore",
  ]);
  assert.throws(() => syncWorkspaceSteps({ quota: true, restart: true }));
});

test("deletion journeys have independent setup profiles and do not replace restore or restart", () => {
  assert.deepEqual(syncWorkspaceSteps(), [
    "setup",
    "resume-setup",
    "replace-key",
    "restore",
    "resume-restore",
    "returning",
  ]);
  assert.deepEqual(syncWorkspaceSteps({ restart: true }), [
    "restart",
    "restart-restore",
  ]);
  for (const deletion of ["copy-deletion", "account-deletion"]) {
    const options = parseSmokeOptions([`--sync-workspace-${deletion}`]);
    assert.deepEqual(
      syncWorkspaceSteps({
        restart: options.syncRestart,
        deletion: options.syncDeletion,
      }),
      ["setup", deletion],
    );
    assert.equal(options.syncOngoing, false);
    assert.throws(
      () => syncWorkspaceSteps({ restart: true, deletion }),
      /Invalid synchronization/,
    );
  }
  assert.throws(
    () => syncWorkspaceSteps({ deletion: "unsupported" }),
    /Invalid synchronization/,
  );
});

for (const flag of syncFlags) {
  test(`${flag} is explicit and cannot fall back to the host`, async (t) => {
    const directory = await temporary(t);
    const file = join(directory, "handoff.json");
    const args = [flag, file];
    await writeFile(file, JSON.stringify(sync), { mode: 0o600 });
    const environment = {
      SITUATE_NATIVE_EXECUTOR: "vm",
      SITUATE_DEV_SYNC_API_URL: "https://external.example",
    };
    const remote = async (kind, args, options) => {
      assert.equal(kind, "native");
      assert.deepEqual(args, [flag]);
      assert.deepEqual(options.sync, sync);
      return 17;
    };
    const local = () => assert.fail("sync must never use the host desktop");
    const transport = { nativeVmConfiguration: () => ({}) };
    assert.equal(
      await nativeMain(args, { environment, transport, remote, local }),
      17,
    );
    await assert.rejects(
      nativeMain(args, { environment: {}, transport, remote, local }),
      /explicit VM/,
    );
    await assert.rejects(
      nativeMain(args, {
        environment,
        transport: { nativeVmConfiguration: () => null },
        remote,
        local,
      }),
      /requires the native VM/,
    );
    await chmod(file, 0o644);
    await assert.rejects(
      nativeMain(args, { environment, transport, remote, local }),
      /private, owned/,
    );
    const link = join(directory, "link");
    await symlink(file, link);
    await assert.rejects(
      nativeMain([args[0], link], { environment, transport, remote, local }),
      { code: "ELOOP" },
    );
  });
}

test("the guest package carries only bounded public trust inputs for the selected journey", async (t) => {
  for (const invalid of [
    { ...sync, apiPort: "localhost:34120" },
    { ...sync, apiPort: 65536 },
    { ...sync, mailPort: sync.apiPort },
    { ...sync, namespace: "1".repeat(63) },
    { ...sync, ca: "bm90IGEgY2E=" },
    { ...sync, ca: `${sync.ca}\n` },
    { ...sync, code: "123456" },
  ])
    assert.throws(() => validateSyncHandoff(invalid), /Invalid disposable/);
  const directory = await temporary(t);
  const executable = join(directory, "fixture");
  await writeFile(executable, "synthetic executable", { mode: 0o700 });
  const staging = join(directory, "staging");
  const options = { run, kind: "native", executable, sync, modes: {} };
  await assert.rejects(
    stagePackage(staging, { ...options, args: [] }),
    /Unexpected synchronization/,
  );
  await assert.rejects(
    stagePackage(staging, {
      ...options,
      args: ["--sync-workspace", "--release"],
    }),
    /Invalid synchronization/,
  );
  await assert.rejects(
    stagePackage(staging, {
      ...options,
      sync: hostedSync,
      args: ["--sync-workspace-ongoing"],
    }),
    /Invalid/,
  );
  await stagePackage(staging, {
    ...options,
    sync: hostedSync,
    args: [hostedFlag],
  });
  assert.deepEqual((await readPackage(staging)).sync, hostedSync);
  for (const flag of syncFlags) {
    const target = join(directory, flag);
    await stagePackage(target, { ...options, args: [flag] });
    const manifest = await readPackage(target);
    assert.deepEqual(manifest.args, [flag]);
    assert.deepEqual(manifest.sync, sync);
  }
});

test("the first upload requires both its publication event and a settled status", async () => {
  const script = await readFile(
    new URL(
      "../app/src-tauri/tests/support/sync-smoke-publication.js",
      import.meta.url,
    ),
    "utf8",
  );
  for (const finalStatus of ["published", "pending"]) {
    const window = {};
    runInNewContext(script, { window });
    const stages = [];
    let receive;
    let unsubscribed = false;
    let reads = 0;
    const result = window.waitForSyncSmokePublication({
      scope: "source",
      listen: (callback) => {
        receive = callback;
        return () => {
          unsubscribed = true;
        };
      },
      start: () => receive("source"),
      wait: async (ready, message, { timeout }) => {
        assert.ok(timeout > 0);
        for (let attempt = 0; attempt < 2; attempt++) {
          if (await ready()) return;
        }
        throw new Error(message);
      },
      readStatus: () => ({
        kind: "status",
        status: ++reads === 1 ? "pending" : finalStatus,
      }),
      readDialog: () => ({}),
      report: (stage) => stages.push(stage),
    });
    if (finalStatus === "published") {
      await result;
      assert.deepEqual(stages, [
        "published-event-no-dialog",
        "status-pending",
        "status-published",
      ]);
    } else {
      await assert.rejects(result, /First upload was not confirmed/);
      assert.deepEqual(stages, ["published-event-no-dialog", "status-pending"]);
    }
    assert.equal(reads, 2);
    assert.ok(unsubscribed);
  }
});

test("restart mail waits for the shared cooldown measured from the first observed sign-in email", async () => {
  const observed = 5000;
  let now = observed + 60000;
  let entered = false;
  const window = {
    nativeSmokeWait: {
      wait: async (ready, _message, { timeout }) => {
        entered = true;
        assert.ok(timeout >= 61000 && timeout <= 62000);
        assert.equal(ready(), false);
        now = observed + 60999;
        assert.equal(ready(), false);
        now = observed + 61000;
        assert.equal(ready(), true);
      },
    },
  };
  const source = await readFile(
    new URL(
      "../app/src-tauri/tests/support/sync-smoke-restart.js",
      import.meta.url,
    ),
    "utf8",
  );
  runInNewContext(source, { window, performance: { now: () => now } });
  assert.throws(() => window.waitForSyncRestartMail(undefined), /not observed/);
  assert.equal(entered, false);
  await window.waitForSyncRestartMail(observed);
  assert.equal(entered, true);
});

test("SSH forwards only fixed reverse Unix sockets to IPv4 loopback on the host", () => {
  assert.deepEqual(
    syncForwardArguments(run.root, { api: 34120, mail: 36148 }),
    [
      "-o",
      "ExitOnForwardFailure=yes",
      "-o",
      "HostKeyAlgorithms=ssh-ed25519",
      "-o",
      "IdentityAgent=none",
      "-R",
      `${parent}/api.sock:127.0.0.1:34120`,
      "-R",
      `${parent}/mail.sock:127.0.0.1:36148`,
    ],
  );
  assert.throws(
    () =>
      syncForwardArguments(run.root, {
        api: "0:example.test:443",
        mail: 36148,
      }),
    /Invalid/,
  );
});

test("the Windows pairing bridge accepts only the current run's token", async (t) => {
  const bridge = await pairBridge(undefined, {}, { reconnectOnly: true });
  t.after(() => bridge.close());
  const [port, token] = bridge.loopback.split(":");
  assert.match(token, /^[a-f0-9]{64}$/);
  async function send(prefix) {
    const client = createConnection({ host: "127.0.0.1", port: Number(port) });
    client.end(prefix + "publisher reconnectOnly");
    let reply = "";
    for await (const chunk of client) reply += chunk;
    return reply;
  }
  assert.equal(await send(""), "!");
  assert.equal(await send("x".repeat(64)), "!");
  assert.equal(await send(token), "1");
});

test("Windows sync relays can take a client offline without stopping the service", async (t) => {
  const server = createServer((client) => client.end("ready"));
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  const relay = await loopbackRelay(server.address().port);
  t.after(() => relay.close());
  async function request() {
    const socket = createConnection({ host: "127.0.0.1", port: relay.port });
    let reply = "";
    for await (const chunk of socket) reply += chunk;
    return reply;
  }
  assert.equal(await request(), "ready");
  relay.setOnline(false);
  assert.equal(await request(), "");
  relay.setOnline(true);
  assert.equal(await request(), "ready");
});

test("the guest relay reaches the owned Unix socket through an ephemeral loopback listener", async (t) => {
  const directory = await temporary(t, "/tmp");
  const path = join(directory, "test.sock");
  await assert.rejects(loopbackRelay(directory), /Missing owned/);
  const upstream = createServer((client) => client.pipe(client));
  upstream.listen(path);
  await once(upstream, "listening");
  t.after(() => upstream.close());
  const publisher = await loopbackRelay(path);
  const receiver = await loopbackRelay(path);
  const connect = (relay) =>
    createConnection({ port: relay.port, host: "127.0.0.1" });
  const echo = async (socket, input) => {
    const result = once(socket, "data");
    socket.write(input);
    assert.equal((await result)[0].toString(), input);
  };
  const peer = connect(publisher);
  try {
    receiver.truncateAfter(5);
    const client = connect(receiver);
    await echo(client, "one");
    const done = once(client, "close");
    client.write("enough to cut the stream");
    await done;
    assert.equal(receiver.truncated, true);
    await echo(peer, "uninterrupted publisher");
    receiver.setOnline(true);
    await echo(connect(receiver), "retry gets the full response");
  } finally {
    const closed = once(peer, "close");
    await Promise.all([publisher.close(), receiver.close()]);
    await closed;
  }
});

test("a gated relay cut ignores earlier traffic and allows the next request", async (t) => {
  const path = join(await temporary(t, "/tmp"), "restore.sock");
  const upstream = createServer((client) => client.pipe(client));
  upstream.listen(path);
  await once(upstream, "listening");
  t.after(() => upstream.close());
  const relay = await loopbackRelay(path);
  const connect = () => createConnection(relay.port, "127.0.0.1");
  const echo = async (socket, input) => {
    socket.write(input);
    assert.equal((await once(socket, "data"))[0].toString(), input);
  };
  let staging = false;
  relay.truncateAfter(5, { when: () => staging, once: true });
  try {
    const client = connect();
    await echo(client, "catalog and manifest");
    assert.equal(relay.truncated, false);
    staging = true;
    await echo(client, "1234");
    assert.equal(relay.truncated, false);
    let received = 0;
    client.on("data", (chunk) => (received += chunk.length));
    const closed = once(client, "close");
    client.write("next response");
    await closed;
    assert.equal(relay.truncated, true);
    assert.ok(
      received <= 1,
      "The in-flight response exceeded the relay budget",
    );
    await echo(connect(), "retry receives the complete response");
  } finally {
    await relay.close();
  }
});

for (const [matches, authorization, reconnectOnly, measureChat, hosted] of [
  [true, false, false, false, true],
  [true, false, false],
  [false, false, false],
  [true, true, false],
  [true, true, false, true],
  [true, false, true],
]) {
  const scenario = hosted
    ? "disconnecting both devices for a hosted upgrade"
    : authorization
      ? measureChat
        ? "measuring chat exchange after authorization"
        : "enabling only authorization checkpoints"
      : reconnectOnly
        ? "reconnecting a stopped copy without the crash journey"
        : matches
          ? "accepting identical fresh code displays"
          : "rejecting different fresh code displays";
  test(`pair bridge requires a denied request before ${scenario}`, async (t) => {
    const path = join(await temporary(t, "/tmp"), "pair.sock");
    const gate = [];
    let restoreAbsent = false;
    const checkpoints = [];
    let directoryBytesVerified = false;
    let writeBytesVerified = false;
    let offlineBytesVerified = false;
    const reconnectStages = [];
    const waitCloseStages = [];
    let signOutPending = false;
    const bridge = await pairBridge(
      path,
      {
        publisher: {
          setOnline: (value) => gate.push(`publisher ${value}`),
        },
        receiver: {
          setOnline: (value) => gate.push(value),
          truncateAfter: (bytes) => gate.push(bytes),
          truncated: true,
        },
      },
      {
        authorization: authorization
          ? async (stage) => checkpoints.push(stage)
          : undefined,
        reconnectOnly,
        hosted,
        measureChat,
        verifyDenied: async () => assert.ok(restoreAbsent),
        verifyOffline: async () => gate.push("checked"),
        verifyOfflineClose: async () => {
          assert.ok(offlineBytesVerified);
          gate.push("offline note checked");
        },
        verifyDirectoryAbsent: async () => gate.push("directory absent"),
        verifyDirectoryReceived: async () => {
          assert.ok(directoryBytesVerified);
          gate.push("directory verified");
        },
        verifyWriteReceived: async () => {
          assert.ok(writeBytesVerified);
          gate.push("write verified");
        },
        observeReconnect: async (stage, binding, copy) => {
          reconnectStages.push([stage, binding, copy]);
        },
        signOutPending: async () => signOutPending,
        observeWaitClose: async (stage, value) => {
          waitCloseStages.push([stage, value]);
        },
      },
    );
    const send = async (message) => {
      const client = createConnection(path);
      client.setEncoding("utf8");
      client.end(message);
      let reply = "";
      for await (const chunk of client) reply += chunk;
      return reply;
    };
    try {
      const copy = "01".repeat(16);
      const approver = "ab".repeat(16);
      const requester = "cd".repeat(16);
      const denied = "ef".repeat(32);
      const fresh = "98".repeat(32);
      const code = "12AB-CD34";
      assert.equal(await send(`publisher references ${copy}:${approver}`), "");
      assert.equal(await send(`receiver offer ${requester}:${fresh}`), "!");
      assert.equal(
        await send(`receiver deniedOffer ${approver}:${denied}`),
        "!",
      );
      assert.equal(
        await send(`receiver deniedOffer ${requester}:${denied}`),
        "",
      );
      assert.equal(await send(`publisher code ${denied}:${code}`), "");
      assert.equal(await send(`publisher matched ${denied}`), "");
      assert.equal(await send(`publisher code ${denied}:${code}`), "!");
      assert.equal(await send(`publisher awaitDenial ${denied}`), "!");
      assert.equal(await send(`receiver code ${denied}:${code}`), "");
      assert.equal(await send(`receiver matched ${denied}`), "yes");
      assert.equal(await send(`receiver denied ${denied}`), "!");
      assert.equal(await send(`receiver awaitDenial ${denied}`), "!");
      assert.equal(await send(`publisher awaitDenial ${fresh}`), "!");
      assert.equal(await send(`publisher awaitDenial ${denied}`), "");
      assert.equal(await send(`receiver denied ${denied}`), "!");
      restoreAbsent = true;
      assert.equal(await send(`receiver denied ${denied}`), "");
      assert.equal(await send(`receiver offer ${requester}:${fresh}`), "!");
      assert.equal(await send(`publisher denialSeen ${denied}`), "");
      assert.equal(await send(`receiver offline 1`), "!");
      assert.equal(await send(`receiver offer ${requester}:${denied}`), "!");
      assert.equal(
        await send(`receiver offer ${"34".repeat(16)}:${fresh}`),
        "!",
      );
      assert.equal(await send(`receiver offer ${requester}:${fresh}`), "");
      assert.equal(await send(`publisher code ${denied}:${code}`), "!");
      assert.equal(await send(`publisher matched ${denied}`), "!");
      assert.equal(await send(`receiver code ${fresh}:${code}`), "");
      assert.equal(await send(`receiver matched ${fresh}`), "");
      assert.equal(await send("receiver offline 1"), "!");
      assert.equal(
        await send(`publisher code ${fresh}:${matches ? code : "AB12-34CD"}`),
        "",
      );
      assert.equal(
        await send(`receiver matched ${fresh}`),
        matches ? "yes" : "!",
      );
      if (!matches) {
        assert.equal(await send("receiver offline 1"), "!");
        assert.deepEqual(gate, []);
        return;
      }
      const ownerBinding = "12345678-0000-4000-8000-0123456789ab";
      const peerBinding = "98765432-0000-4000-8000-0123456789ab";
      assert.equal(
        await send("receiver authorization"),
        authorization ? "1" : "",
      );
      assert.equal(await send("receiver signedOut 1"), "!");
      if (authorization) {
        assert.equal(await send(`receiver ownerBase ${ownerBinding}`), "!");
        assert.equal(await send(`publisher ownerBase ${ownerBinding}`), "");
        assert.equal(await send(`receiver peerBase ${peerBinding}`), "");
        assert.equal(await send("receiver signedOut 1"), "");
        assert.equal(await send("publisher ownerLost 1"), "");
        assert.equal(await send("publisher ownerRenewed 1"), "!");
        assert.equal(await send("receiver peerLost 1"), "");
        assert.equal(await send("publisher ownerRenewed 1"), "");
        assert.equal(await send("publisher remoteSignOut 1"), "!");
        assert.equal(await send("receiver peerRenewed 1"), "");
        assert.equal(await send("publisher remoteSignOut 1"), "");
        assert.equal(await send("receiver peerBlocked 1"), "!");
        assert.equal(await send("receiver peerTried 1"), "");
        assert.equal(await send("publisher ownerWrote 1"), "");
        assert.throws(
          () => bridge.verifyAuthorizationComplete(),
          /final check/,
        );
        assert.equal(await send("receiver peerBlocked 1"), "");
        assert.equal(await send("publisher ownerReceived 1"), "!");
        assert.equal(await send("receiver peerResumed 1"), "");
        assert.equal(await send("publisher ownerReceived 1"), "");
        if (measureChat) {
          assert.throws(
            () => bridge.verifyAuthorizationComplete(),
            /final check/,
          );
          assert.equal(await send("receiver chatSent 1609459200000"), "!");
          assert.equal(await send("publisher chatReady 1"), "");
          assert.equal(await send("receiver chatSent 1609459200000"), "");
          assert.equal(await send("receiver turnSent 1609459201000"), "!");
          assert.equal(await send("publisher chatRead 1"), "");
          assert.equal(await send("receiver turnSent 1609459201000"), "");
          assert.equal(await send("publisher turnRead 1"), "");
        } else assert.equal(await send("publisher chatReady 1"), "!");
        bridge.verifyAuthorizationComplete();
        assert.equal(await send("receiver offline 1"), "!");
        assert.deepEqual(checkpoints, [
          "ownerBase",
          "peerBase",
          "signedOut",
          "ownerLost",
          "peerLost",
          "ownerRenewed",
          "peerRenewed",
          "remoteSignOut",
          "peerTried",
          "ownerWrote",
          "peerBlocked",
          "peerResumed",
          "ownerReceived",
          ...(measureChat
            ? ["chatReady", "chatSent", "chatRead", "turnSent", "turnRead"]
            : []),
        ]);
        assert.deepEqual(gate, []);
        return;
      }
      assert.equal(
        await send("receiver reconnectOnly"),
        reconnectOnly ? "1" : "",
      );
      const restoredAnchor = "34".repeat(20);
      assert.equal(await send(`receiver binding ${peerBinding}`), "!");
      assert.equal(await send("publisher restoredReceived 1"), "!");
      assert.equal(
        await send(`publisher restoredUpload ${restoredAnchor}`),
        "!",
      );
      assert.equal(
        await send(`receiver restoredUpload ${restoredAnchor}`),
        "!",
      );
      assert.equal(await send("receiver restoredOnline 1"), "!");
      assert.equal(await send("publisher restoredOffline 1"), "!");
      assert.equal(await send("receiver restoredOffline 1"), "");
      assert.equal(await send("receiver restoredOnline 1"), "");
      assert.deepEqual(
        gate.splice(0),
        hosted
          ? ["publisher false", false, "publisher true", true]
          : [false, true],
      );
      assert.equal(await send(`receiver restoredUpload ${restoredAnchor}`), "");
      assert.equal(await send("publisher restoredUpload"), restoredAnchor);
      assert.equal(await send("receiver restoredReceived 1"), "!");
      assert.equal(await send("publisher restoredReceived 1"), "");
      if (hosted) {
        assert.equal(await send("publisher continued 1"), "");
        assert.equal(await send("receiver continued"), "1");
        return;
      }
      if (reconnectOnly) {
        assert.equal(await send(`receiver binding ${peerBinding}`), "");
        assert.equal(await send("receiver stopped 1"), "!");
        assert.equal(await send("publisher continued 1"), "");
        assert.equal(await send("receiver stopped 1"), "");
        assert.equal(await send("publisher last 1"), "");
        assert.equal(await send("receiver reconnected 1"), "!");
        assert.equal(await send("receiver reopenPaused 1"), "");
        assert.equal(await send("receiver reconnectCancel 1"), "");
        assert.equal(await send("publisher reconnectReady 1"), "");
        assert.equal(await send("receiver reconnected 1"), "");
        assert.deepEqual(reconnectStages, [
          ["stopped", peerBinding, copy],
          ["reconnectReady", peerBinding, copy],
        ]);
        assert.equal(
          await send("receiver waitCloseOffline 1796620000000"),
          "!",
        );
        assert.equal(await send("publisher readyToWait 1"), "");
        assert.equal(await send("receiver waitCloseOffline 1796620000000"), "");
        assert.equal(await send("receiver waitCloseDone 1"), "!");
        assert.equal(await send("receiver waitCloseOnline 1"), "");
        assert.equal(await send("receiver waitCloseDone 1"), "");
        assert.equal(await send("receiver unreadableClosed 1"), "!");
        assert.equal(await send("receiver unreadableSync 1"), "");
        assert.equal(await send("receiver unreadableClosed 1"), "");
        assert.deepEqual(waitCloseStages, [
          ["waitCloseOffline", "1796620000000"],
          ["waitCloseOnline", "1"],
          ["waitCloseDone", "1"],
          ["unreadableSync", "1"],
          ["unreadableClosed", "1"],
        ]);
        assert.equal(await send("receiver signOutOnline 1"), "!");
        assert.equal(await send("receiver signOutOffline 1"), "");
        assert.equal(await send("receiver signOutOnline 1"), "!");
        signOutPending = true;
        assert.equal(await send("receiver signOutOnline 1"), "");
        assert.equal(await send("receiver signOutCleared"), "");
        assert.equal(await send("receiver signOutDone 1"), "!");
        signOutPending = false;
        assert.equal(await send("receiver signOutCleared"), "1");
        assert.equal(await send("receiver signOutDone 1"), "");
        assert.deepEqual(gate, [false, true, false, true]);
        return;
      }
      assert.equal(await send(`publisher ownerBase ${ownerBinding}`), "!");
      assert.equal(await send("publisher offline 1"), "!");
      assert.equal(await send("receiver online 1"), "!");
      assert.equal(await send("receiver closeOffline 1796620000000"), "!");
      assert.equal(
        await send("receiver binding 83901d28-121a-4f08-a0c5-406aad7c7c17"),
        "",
      );
      assert.equal(await send("receiver closeOffline 1796620000000"), "");
      assert.equal(await send("receiver offlineClosed 1"), "!");
      assert.equal(await send("receiver offlineReopen 1"), "!");
      offlineBytesVerified = true;
      assert.equal(await send("receiver offlineClosed 1"), "");
      assert.equal(await send("receiver offlineSynced 1"), "!");
      assert.equal(await send("receiver offlineReopen 1"), "");
      assert.equal(await send("receiver offline 1"), "!");
      assert.equal(await send("receiver offlineSynced 1"), "");
      assert.equal(await send("receiver offline 1"), "");
      assert.equal(await send("receiver transfer 1"), "!");
      assert.equal(await send("publisher following 1"), "");
      assert.equal(await send("receiver transfer 1"), "");
      assert.equal(await send("receiver online 1"), "");
      assert.deepEqual(gate, [
        false,
        "offline note checked",
        true,
        false,
        65536,
        "checked",
        true,
      ]);
      const revision = "ae".repeat(20);
      assert.equal(await send(`publisher directory ${revision}`), "!");
      assert.equal(await send("receiver directoryReady 1"), "");
      assert.equal(await send("receiver directoryApplied 1"), "!");
      assert.equal(await send("publisher directory 1"), "!");
      assert.equal(await send(`publisher directory ${revision}`), "");
      assert.equal(await send("receiver directory"), revision);
      assert.equal(await send("receiver directoryApplied 1"), "!");
      assert.equal(await send("publisher writePublished 1"), "!");
      assert.equal(await send("receiver stopped 1"), "!");
      directoryBytesVerified = true;
      assert.equal(await send("receiver directoryApplied 1"), "");
      assert.equal(await send("receiver stopped 1"), "!");
      assert.equal(await send("receiver conflictOffline 1"), "!");
      assert.equal(await send("publisher writePublished 1"), "");
      assert.equal(await send("receiver conflictOffline 1"), "!");
      writeBytesVerified = true;
      assert.equal(await send("receiver conflictOffline 1"), "");
      assert.equal(await send("publisher publisherOnline 1"), "!");
      const receiverAnchors = `${"aa".repeat(20)}:${"bb".repeat(20)}`;
      const publisherAnchors = `${"cc".repeat(20)}:${"dd".repeat(20)}`;
      assert.equal(await send("receiver receiverEdited 1"), "!");
      assert.equal(
        await send(`receiver receiverEdited ${receiverAnchors}`),
        "",
      );
      assert.equal(await send("publisher receiverEdited"), receiverAnchors);
      assert.equal(
        await send(`publisher publisherEdited ${publisherAnchors}`),
        "!",
      );
      assert.equal(await send("publisher publisherOnline 1"), "");
      assert.equal(await send("receiver conflictOnline 1"), "!");
      assert.equal(
        await send(`publisher publisherEdited ${publisherAnchors}`),
        "",
      );
      assert.equal(await send("receiver publisherEdited"), publisherAnchors);
      assert.equal(await send("receiver conflictOnline 1"), "");
      const copyId = "82901d28-121a-8f08-a0c5-406aad7c7c17";
      assert.equal(await send("receiver resolutionSent 1"), "!");
      assert.equal(await send(`receiver resolutionSent ${copyId}`), "");
      assert.equal(await send("publisher resolutionSent"), copyId);
      assert.equal(await send("publisher continued 1"), "");
      assert.equal(await send("receiver stopped 1"), "!");
      assert.equal(await send("receiver firstMixOffline 1"), "");
      assert.equal(await send("receiver firstMixHead 1"), "!");
      assert.equal(await send("publisher firstMixNote 1"), "");
      assert.equal(await send("receiver firstMixChat 1"), "");
      assert.equal(await send("receiver firstMixHead 1"), "");
      assert.equal(await send("publisher firstMixMerged 1"), "");
      assert.equal(await send("receiver nextMixOffline 1"), "");
      assert.equal(await send("publisher nextMixNote 1"), "");
      assert.equal(await send("publisher nextMixHead 1"), "!");
      assert.equal(await send("receiver nextMixChat 1"), "");
      assert.equal(await send("publisher nextMixHead 1"), "");
      assert.equal(await send("receiver nextMixMerged 1"), "");
      assert.equal(await send("receiver settingsApplied 1"), "!");
      assert.equal(await send("publisher settingsHead 1"), "");
      assert.equal(await send("receiver settingsApplied 1"), "");
      assert.equal(await send("receiver continuedChat 1"), "");
      assert.equal(await send("publisher chatApplied 1"), "");
      assert.equal(await send("publisher pluginHead 1"), "");
      assert.equal(await send("receiver pluginApplied 1"), "");
      assert.equal(await send("publisher scheduleHead 1"), "!");
      assert.equal(await send("publisher pluginRevision 1"), "");
      assert.equal(await send("receiver revisionSeen 1"), "");
      assert.equal(await send("publisher scheduleHead 1"), "");
      assert.equal(await send("receiver scheduleSeen 1"), "");
      assert.equal(await send("receiver draftReady 1"), "!");
      assert.equal(await send("receiver draftReady 1796620000000"), "");
      assert.equal(await send("publisher draftOnline 1"), "");
      assert.equal(await send("publisher draftHead 1"), "");
      assert.equal(await send("publisher receiveHead 1"), "!");
      assert.equal(await send("publisher receiveCut 1"), "!");
      assert.equal(await send("receiver draftStored 1"), "!");
      const advanced = bridge.advanceInterruptedReceive();
      assert.equal(await send("publisher receiveCut"), "1");
      assert.equal(await send("publisher receiveHead 1"), "");
      await advanced;
      assert.equal(await send("receiver draftStored 1"), "");
      assert.equal(await send("publisher draftNewHead 1"), "");
      assert.equal(await send("receiver draftUpdated 1"), "");
      assert.equal(await send("receiver stopped 1"), "");
      assert.equal(await send("receiver reopenPaused 1"), "!");
      assert.equal(await send("publisher last 1"), "");
      assert.equal(await send("receiver reconnectCancel 1"), "!");
      assert.equal(await send("receiver reopenPaused 1"), "");
      assert.equal(await send("publisher reconnectReady 1"), "!");
      assert.equal(await send("receiver reconnected 1"), "!");
      assert.equal(await send("receiver reconnectCancel 1"), "");
      assert.equal(await send("receiver reconnectReady 1"), "!");
      assert.equal(await send("publisher reconnectReady 1"), "");
      assert.equal(await send("publisher reconnected 1"), "!");
      assert.equal(await send("receiver reconnected 1"), "");
      const binding = "83901d28-121a-4f08-a0c5-406aad7c7c17";
      assert.deepEqual(reconnectStages, [
        ["stopped", binding, copy],
        ["reconnectReady", binding, copy],
      ]);
      assert.deepEqual(gate.slice(7), [
        "directory absent",
        "directory verified",
        "write verified",
        false,
        "publisher false",
        "publisher true",
        true,
        false,
        "publisher false",
        true,
        "publisher true",
        false,
        "publisher false",
        "publisher true",
        true,
        "publisher false",
        "publisher true",
      ]);
    } finally {
      await bridge.close();
    }
  });
}

test("authorization checkpoints preserve the peer folder and exact integrated cursor", async (t) => {
  const root = await temporary(t);
  const profile = join(root, "receiver");
  const cursorDir = join(profile, "sync-integration-v2");
  const workspace = join(root, "workspace-smoke-123", "Paired garden");
  await Promise.all([
    mkdir(cursorDir, { recursive: true }),
    mkdir(workspace, { recursive: true }),
  ]);
  const location = { name: "Paired garden", handle: workspace };
  await writeFile(
    join(profile, "workspaces-v1.json"),
    JSON.stringify({ known: [location], restore: [location] }),
  );
  const binding = "98765432-0000-4000-8000-0123456789ab";
  const cursor = (head) =>
    writeFile(
      join(cursorDir, binding),
      Buffer.concat([
        Buffer.alloc(32),
        Buffer.from(
          JSON.stringify({
            integrated: { head },
            integrated_at: 1700000000000,
          }),
        ),
      ]),
    );
  await cursor({ revision: "first" });
  await writeFile(
    join(workspace, "gate.md"),
    "The garden gate opens at ten.\n",
  );
  const check = authorizationObservations(await realpath(root));
  await check("peerBase", "receiver", binding);
  await check("peerLost", "receiver", "1");
  await check("peerRenewed", "receiver", "1");
  await assert.rejects(check("peerBlocked", "receiver", "1"));
  await writeFile(
    join(workspace, "gate.md"),
    "The garden gate needs a new latch.\n",
  );
  await check("peerBlocked", "receiver", "1");
  await cursor({ revision: "new" });
  await assert.rejects(check("peerBlocked", "receiver", "1"));
});

test("paired resolution requires exact merged bytes, task identities and no duplicate", async (t) => {
  const source = await temporary(t);
  const received = await temporary(t);
  const originalId = "83901d28-121a-4f08-a0c5-406aad7c7c17";
  const freshId = "82901d28-121a-8f08-a0c5-406aad7c7c17";
  const frontmatter =
    "---\nsituate-id: 'cd906f2c-d76e-4927-bb88-8ad0fa2b6101'\nowner: garden\n---\n\n";
  const task = (title, id) =>
    `${frontmatter}- [ ] ${title} <!-- situate-task-id: ${id} -->\n[Task](situate:${id})\n`;
  const copy = task("Plan spring beds", freshId);
  const receivedCopy = join(received, "garden-plan (Conflict copy).md");
  const mergedGate =
    "The garden gate opens at nine.\nBeds need mulch.\nSeedlings need shade.\nThe gate closes at eight.\n";
  for (const workspace of [source, received]) {
    await writeFile(join(workspace, "gate.md"), mergedGate);
    await writeFile(
      join(workspace, "garden-plan.md"),
      task("Plan winter beds", originalId),
    );
    await writeFile(join(workspace, "garden-plan (Conflict copy).md"), copy);
  }
  await verifyPairResolution(source, received);
  const receivedGate = join(received, "gate.md");
  await writeFile(receivedGate, mergedGate.replace("at eight", "at six"));
  await assert.rejects(verifyPairResolution(source, received));
  await writeFile(receivedGate, mergedGate);
  for (const changed of [
    task("Plan spring beds", originalId),
    task("Plan spring beds", "92901d28-121a-8f08-a0c5-406aad7c7c17"),
    copy.replace("owner: garden", "owner: orchard"),
    copy.replace("cd906f2c-d76e-4927-bb88-8ad0fa2b6101", freshId),
    copy.replace(`(situate:${freshId})`, `(situate:${originalId})`),
  ]) {
    await writeFile(receivedCopy, changed);
    await assert.rejects(verifyPairResolution(source, received));
  }
  await writeFile(receivedCopy, copy);
  await writeFile(join(received, "garden-plan (Conflict copy 2).md"), copy);
  await assert.rejects(verifyPairResolution(source, received));
});
