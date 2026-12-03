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
import { syncForwardArguments } from "../../tools/native-vm.mjs";
import { validateSyncHandoff } from "./native-smoke-sync-handoff.mjs";
import { loopbackRelay } from "./native-smoke-sync.mjs";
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

test("sync is explicit and cannot fall back to the host", async (t) => {
  const directory = await temporary(t);
  const file = join(directory, "handoff.json");
  const args = ["--sync-workspace", file];
  await writeFile(file, JSON.stringify(sync), { mode: 0o600 });
  const environment = {
    SITUATE_NATIVE_EXECUTOR: "vm",
    SITUATE_DEV_SYNC_API_URL: "https://external.example",
  };
  const remote = async (kind, args, options) => {
    assert.equal(kind, "native");
    assert.deepEqual(args, ["--sync-workspace"]);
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
  await stagePackage(staging, { ...options, args: ["--sync-workspace"] });
  assert.deepEqual((await readPackage(staging)).sync, sync);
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
  const upstream = createServer((client) =>
    client.once("data", (value) => client.write(value)),
  );
  upstream.listen(path);
  await once(upstream, "listening");
  t.after(() => upstream.close());
  const relay = await loopbackRelay(path);
  const client = createConnection({ port: relay.port, host: "127.0.0.1" });
  try {
    await once(client, "connect");
    client.write("opaque TLS bytes");
    const [echo] = await once(client, "data");
    assert.equal(echo.toString(), "opaque TLS bytes");
  } finally {
    const closed = once(client, "close");
    await relay.close();
    await closed;
  }
});
