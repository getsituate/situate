import assert from "node:assert/strict";
import { once } from "node:events";
import {
  chmod,
  mkdtemp,
  readFile,
  rm,
  symlink,
  writeFile,
} from "node:fs/promises";
import { createConnection, createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { runInNewContext } from "node:vm";
import { syncForwardArguments } from "../../tools/native-vm.mjs";
import { parseSmokeOptions } from "./native-smoke-runtime.mjs";
import { validateSyncHandoff } from "./native-smoke-sync-handoff.mjs";
import { loopbackRelay, syncWorkspaceSteps } from "./native-smoke-sync.mjs";
import { pairBridge, verifyPairResolution } from "./native-smoke-sync-pair.mjs";
import { readPackage, stagePackage } from "./native-vm-package.mjs";
import { main as nativeMain } from "./test-native.mjs";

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

async function temporary(t, path = tmpdir()) {
  const directory = await mkdtemp(join(path, "sync-vm-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  return directory;
}

const syncFlags = [
  "--sync-workspace",
  "--sync-workspace-ongoing",
  "--sync-workspace-restart",
  "--sync-workspace-copy-deletion",
  "--sync-workspace-account-deletion",
];

test("deletion journeys have independent setup profiles and do not replace restore or restart", () => {
  assert.deepEqual(syncWorkspaceSteps(), ["setup", "restore"]);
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
  for (const flag of syncFlags) {
    const target = join(directory, flag);
    await stagePackage(target, { ...options, args: [flag] });
    const manifest = await readPackage(target);
    assert.deepEqual(manifest.args, [flag]);
    assert.deepEqual(manifest.sync, sync);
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

for (const matches of [true, false]) {
  test(`pair bridge ${matches ? "accepts identical" : "rejects different"} independent code displays`, async (t) => {
    const path = join(await temporary(t, "/tmp"), "pair.sock");
    const gate = [];
    let directoryBytesVerified = false;
    let writeBytesVerified = false;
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
        verifyOffline: async () => gate.push("checked"),
        verifyDirectoryAbsent: async () => gate.push("directory absent"),
        verifyDirectoryReceived: async () => {
          assert.ok(directoryBytesVerified);
          gate.push("directory verified");
        },
        verifyWriteReceived: async () => {
          assert.ok(writeBytesVerified);
          gate.push("write verified");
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
      assert.equal(await send("publisher code 12AB-CD34"), "");
      assert.equal(await send("publisher matched"), "");
      assert.equal(await send("publisher code 12AB-CD34"), "!");
      assert.equal(
        await send(`receiver code ${matches ? "12AB-CD34" : "AB12-34CD"}`),
        "",
      );
      assert.equal(await send("receiver matched"), matches ? "yes" : "!");
      assert.equal(await send("receiver code"), "!");
      assert.equal(await send("publisher offline 1"), "!");
      assert.equal(await send("receiver online 1"), "!");
      assert.equal(await send("receiver offline 1"), "");
      assert.equal(await send("receiver transfer 1"), "!");
      assert.equal(await send("publisher following 1"), "");
      assert.equal(await send("receiver transfer 1"), "");
      assert.equal(await send("receiver online 1"), "");
      assert.deepEqual(gate, [false, 65536, "checked", true]);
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
      assert.equal(await send("receiver stopped 1"), "");
      assert.equal(await send("receiver reopenPaused 1"), "!");
      assert.equal(await send("publisher last 1"), "");
      assert.equal(await send("receiver reopenPaused 1"), "");
      assert.deepEqual(gate.slice(4), [
        "directory absent",
        "directory verified",
        "write verified",
        false,
        "publisher false",
        "publisher true",
        true,
      ]);
    } finally {
      await bridge.close();
    }
  });
}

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
