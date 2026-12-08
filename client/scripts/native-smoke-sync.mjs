import assert from "node:assert/strict";
import {
  lstat,
  mkdir,
  readFile,
  readdir,
  realpath,
  writeFile,
} from "node:fs/promises";
import { createServer, createConnection } from "node:net";
import { once } from "node:events";
import { join, relative } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { createHash, X509Certificate } from "node:crypto";
import { request as httpsRequest } from "node:https";
import {
  syncSocketPaths,
  validateSyncHandoff,
} from "./native-smoke-sync-handoff.mjs";

export async function loopbackRelay(path) {
  if (!(await lstat(path)).isSocket())
    throw new Error("Missing owned synchronization tunnel.");
  const connections = new Set();
  let online = true;
  let remaining = null;
  let truncated = false;
  const disconnect = () => {
    for (const socket of connections) socket.destroy();
  };
  const server = createServer((client) => {
    if (!online) return client.destroy();
    const upstream = createConnection({ path });
    for (const [socket, peer] of [
      [client, upstream],
      [upstream, client],
    ]) {
      connections.add(socket);
      socket.on("error", () => peer.destroy());
      socket.once("close", () => {
        connections.delete(socket);
        peer.destroy();
      });
    }
    client.pipe(upstream);
    if (remaining === null) {
      upstream.pipe(client);
    } else {
      client.on("drain", () => upstream.resume());
      upstream.on("data", (chunk) => {
        if (!online) return;
        if (chunk.length >= remaining) {
          truncated = true;
          online = false;
          if (remaining > 0) client.write(chunk.subarray(0, remaining));
          disconnect();
        } else {
          remaining -= chunk.length;
          if (!client.write(chunk)) upstream.pause();
        }
      });
    }
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  return {
    port: server.address().port,
    setOnline(value) {
      remaining = null;
      online = value;
      if (!online) disconnect();
    },
    truncateAfter(bytes) {
      disconnect();
      remaining = bytes;
      truncated = false;
      online = true;
    },
    get truncated() {
      return truncated;
    },
    async close() {
      disconnect();
      await new Promise((resolve, reject) => {
        server.close((error) => (error ? reject(error) : resolve()));
      });
    },
  };
}

export function checkTls(port, der) {
  const ca = new X509Certificate(Buffer.from(der, "base64")).toString();
  return new Promise((resolve, reject) => {
    const request = httpsRequest(
      {
        hostname: "127.0.0.1",
        port,
        path: "/readyz",
        ca,
        agent: false,
        signal: AbortSignal.timeout(5000),
      },
      (response) => {
        response.resume();
        if (response.statusCode === 200) resolve();
        else
          reject(new Error("Disposable synchronization service is not ready."));
      },
    );
    request.once("error", reject);
    request.end();
  });
}

export async function createSyncProfile(isolated, step, api, mail, sync) {
  const directory = join(isolated.root, step);
  await mkdir(directory, { mode: 0o700 });
  await mkdir(join(directory, "scratch"), { mode: 0o700 });
  const write = (name, value) =>
    writeFile(join(directory, name), value, { flag: "wx", mode: 0o600 });
  await write(".smoke-owner", isolated.owner);
  await write(
    "sync-smoke.json",
    JSON.stringify({
      apiPort: api.port,
      mailPort: mail.port,
      ca: sync.ca,
      namespace: sync.namespace,
      email: `workspace-${isolated.owner}@example.test`,
    }),
  );
  return directory;
}

export function syncWorkspaceSteps({
  restart = false,
  deletion,
  quota = false,
} = {}) {
  if (quota) {
    if (restart || deletion !== undefined)
      throw new Error("Quota checks require their own store.");
    return ["quota-setup", "quota-check", "quota-restore"];
  }
  if (deletion !== undefined) {
    if (restart || !["copy-deletion", "account-deletion"].includes(deletion))
      throw new Error("Invalid synchronization deletion journey.");
    return ["setup", deletion];
  }
  return restart
    ? ["restart", "restart-restore"]
    : ["setup", "resume-setup", "replace-key", "restore", "returning"];
}

async function interruptedFirstOffer(root) {
  const journals = join(root, "sync-mutation-journal");
  const records = (await readdir(journals)).filter((name) =>
    name.endsWith(".pending"),
  );
  assert.equal(records.length, 1, "Expected one pending publication");
  const binding = records[0].slice(0, -".pending".length);
  assert.match(binding, /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/u);
  const pending = join(journals, records[0]);
  const spool = join(journals, `${binding}.publication`);
  assert.ok((await lstat(spool)).size > 56 * 1024 * 1024);
  const cursor = join(root, "sync-integration-v2", binding);
  const state = JSON.parse((await readFile(cursor)).subarray(32));
  assert.equal(state.integrated, null);
  assert.ok(
    state.offered?.captured,
    "Expected a sealed but unconfirmed revision",
  );
  return { cursor, pending, spool, offer: state.offered };
}

async function verifyResumedFirstOffer({ cursor, pending, spool, offer }) {
  const state = JSON.parse((await readFile(cursor)).subarray(32));
  assert.deepEqual(state.integrated, offer.captured);
  assert.ok(
    Number.isSafeInteger(state.integrated_at) && state.integrated_at > 0,
  );
  if (state.offered) assert.deepEqual(state.offered.operation, offer.operation);
  for (const path of [pending, spool])
    await assert.rejects(lstat(path), { code: "ENOENT" });
  console.log(
    "The interrupted first upload confirmed the original sealed revision.",
  );
}

async function soleCursor(root) {
  const directory = join(root, "sync-integration-v2");
  const names = (await readdir(directory)).filter((name) =>
    /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/u.test(name),
  );
  assert.equal(
    names.length,
    1,
    "Expected exactly one synchronization checkpoint",
  );
  return JSON.parse((await readFile(join(directory, names[0]))).subarray(32));
}

async function checkGardenBytes(workspace) {
  assert.deepEqual(
    await readFile(join(workspace, "gate.md")),
    Buffer.from("The garden gate opens at ten.\n"),
  );
}

export async function runSyncWorkspaceSmoke(
  executable,
  options,
  isolated,
  sync,
  phase,
  journey = {},
) {
  validateSyncHandoff(sync);
  const steps = syncWorkspaceSteps(journey);
  const creator = steps[0];
  const next = steps.find((step) =>
    [
      "restore",
      "restart-restore",
      "quota-restore",
      "copy-deletion",
      "account-deletion",
    ].includes(step),
  );
  const paths = syncSocketPaths(join(isolated.root, ".."));
  const relays = [];
  try {
    for (const path of [paths.api, paths.mail])
      relays.push(await loopbackRelay(path));
    const [api, mail] = relays;
    await checkTls(api.port, sync.ca);
    const runStep = (step, directory, interrupt = false) =>
      phase(executable, {
        ...options,
        args: [`--sync-workspace-smoke=${step}`],
        env: {
          ...options.env,
          SITUATE_SMOKE_ROOT: directory,
          TMPDIR: join(directory, "scratch"),
          SITUATE_SMOKE_INTERRUPT_UPLOAD: interrupt ? "1" : "",
        },
        phase: `synchronization ${step}`,
        timeout: 170000,
        expectedBlockingStage: interrupt ? "sync-first-unit-staged" : undefined,
      });
    const setupDirectory = join(isolated.root, creator);
    const resumeFirstUpload = steps.includes("resume-setup");
    let interruptedOffer;
    let quotaBaseline;
    for (const step of steps.filter((step) => step !== "returning")) {
      const directory =
        step === "replace-key" ||
        step === "resume-setup" ||
        step === "quota-check"
          ? setupDirectory
          : await createSyncProfile(isolated, step, api, mail, sync);
      if (step === next) {
        // Requesting another code for the same address has a 60-second cooldown.
        await delay(61000, undefined, { signal: options.signal });
      }
      const interrupt = step === "setup" && resumeFirstUpload;
      await runStep(step, directory, interrupt);
      if (step === "quota-setup") quotaBaseline = await soleCursor(directory);
      if (step === "quota-check") {
        assert.ok(quotaBaseline?.integrated && quotaBaseline.integrated_at > 0);
        const after = await soleCursor(directory);
        assert.deepEqual(after.integrated, quotaBaseline.integrated);
        assert.equal(after.integrated_at, quotaBaseline.integrated_at);
        const local = await readFile(
          join(directory, "Garden", "large-note.bin"),
        );
        assert.equal(local.length, 12 * 1024 * 1024);
        assert.equal(
          createHash("sha256").update(local).digest("hex"),
          "4ae23179ecc6270c4dff9ba4cf4bed715941a2bc03b1eddfad4c598bbef95105",
        );
      }
      if (interrupt) interruptedOffer = await interruptedFirstOffer(directory);
      if (step === "resume-setup")
        await verifyResumedFirstOffer(interruptedOffer);
    }
    const source = join(setupDirectory, "Garden");
    await checkGardenBytes(source);
    if (journey.deletion === "account-deletion") return;
    const preserving = journey.deletion === "copy-deletion";
    const restoredRoot = join(isolated.root, next);
    const { known, restore } = JSON.parse(
      await readFile(join(restoredRoot, "workspaces-v1.json"), "utf8"),
    );
    assert.equal(
      known.length,
      1,
      "Expected one restored workspace in the registry",
    );
    assert.deepEqual(restore, preserving ? [] : known);
    const installed = await realpath(known[0].handle);
    const name = preserving ? "Preserved garden" : "Restored garden";
    assert.match(
      relative(isolated.root, installed),
      new RegExp(`^workspace-smoke-[0-9]+/${name}$`, "u"),
      "Install did not use an isolated workspace folder outside app data",
    );
    assert.equal(known[0].name, name);
    await checkGardenBytes(installed);
    if (preserving)
      assert.deepEqual(
        (await soleCursor(restoredRoot)).integrated,
        (await soleCursor(setupDirectory)).integrated,
      );
    if (journey.quota) {
      await assert.rejects(lstat(join(installed, "large-note.bin")), {
        code: "ENOENT",
      });
      assert.deepEqual(
        (await soleCursor(restoredRoot)).integrated,
        quotaBaseline.integrated,
      );
      console.log(
        "The restored revision matches the predecessor of the rejected upload.",
      );
    }
    if (creator === "setup") {
      const records = ".situate/conversations";
      const names = Array.from(
        { length: 85 },
        (_, index) => `garden-${String(index).padStart(2, "0")}`,
      );
      assert.deepEqual((await readdir(join(installed, records))).sort(), names);
      for (const name of names) {
        const expected =
          name === "garden-00"
            ? ["metadata.json"]
            : ["metadata.json", "history.jsonl"];
        for (const record of expected) {
          assert.deepEqual(
            await readFile(join(installed, records, name, record)),
            await readFile(join(source, records, name, record)),
          );
        }
      }
      const history = await readFile(
        join(installed, records, "garden-00/history.jsonl"),
        "utf8",
      );
      assert.doesNotMatch(history, /fixture-provider-only/u);
      const entries = history
        .trimEnd()
        .split("\n")
        .map((line) => JSON.parse(line));
      const result = entries.find((entry) => entry.id === "tool-result");
      assert.equal(
        result.data.message.content[0].text,
        "There are two seedlings.",
      );
      assert.equal(
        entries.find((entry) => entry.id === "tool-outcome").data.data
          .resultEntryId,
        result.id,
      );
      const metadata = JSON.parse(
        await readFile(
          join(installed, records, "garden-00/metadata.json"),
          "utf8",
        ),
      );
      const [attachment] = metadata.legacyDraft.attachments;
      assert.deepEqual(
        await readFile(
          join(installed, ".situate", `attachment-${attachment.id}.bin`),
        ),
        Buffer.from("Seedlings: two.\n"),
      );
      const runtime = ".situate/plugins/garden-review/.runtime";
      for (const record of [
        "schedules.json",
        "schedule-manual-runs/daily-2d61023d-d375-4ecb-99c6-bffd6d20fd50.json",
      ]) {
        assert.deepEqual(
          await readFile(join(installed, runtime, record)),
          await readFile(join(source, runtime, record)),
        );
      }
      await assert.rejects(
        lstat(join(installed, runtime, "runtime-state.json")),
        { code: "ENOENT" },
      );
      const currentName = 'Café "open"?.md';
      for (const workspace of [source, installed]) {
        assert.deepEqual(
          await readFile(join(workspace, currentName)),
          Buffer.from("The garden opens on Friday.\n"),
        );
        await assert.rejects(lstat(join(workspace, "Café.md")), {
          code: "ENOENT",
        });
      }
      for (const name of [
        ".DS_Store",
        "history.git/refs/.DS_Store",
        "import-notes.txt",
      ]) {
        assert.deepEqual(
          await readFile(join(source, ".situate", name)),
          Buffer.from("Only on the source device"),
        );
        await assert.rejects(lstat(join(installed, ".situate", name)), {
          code: "ENOENT",
        });
      }
    }
    const records = ["workspace.json", "localization.json"];
    if (creator === "setup")
      records.push(
        "appearance.json",
        "keyboard-shortcuts.json",
        "history.git/refs/heads/main",
      );
    for (const record of records) {
      assert.deepEqual(
        await readFile(join(installed, ".situate", record)),
        await readFile(join(source, ".situate", record)),
      );
    }
    if (steps.includes("returning")) {
      console.log("Restored workspace matches the source's portable records.");
      // Allow the metadata checks but not another snapshot download on the publisher.
      api.truncateAfter(256 * 1024);
      await runStep("returning", join(isolated.root, creator));
      assert.equal(
        api.truncated,
        false,
        "The returning publisher requested snapshot payloads.",
      );
    }
  } finally {
    for (const relay of relays.reverse()) await relay.close();
  }
}
