import assert from "node:assert/strict";
import { existsSync, readdirSync } from "node:fs";
import {
  cp,
  lstat,
  mkdir,
  rename,
  readFile,
  readdir,
  realpath,
  writeFile,
} from "node:fs/promises";
import { createServer, createConnection } from "node:net";
import { once } from "node:events";
import { basename, dirname, join, relative } from "node:path";
import { createHash, randomBytes, X509Certificate } from "node:crypto";
import { request as httpsRequest } from "node:https";
import {
  compareCodeUnits,
  syncEndpoints,
  validateSyncHandoff,
} from "./native-smoke-sync-handoff.mjs";

export async function loopbackRelay(path) {
  const tcp = Number.isInteger(path) && path > 0 && path <= 65535;
  if (!tcp && !(await lstat(path)).isSocket())
    throw new Error("Missing owned synchronization tunnel.");
  const connections = new Set();
  let online = true;
  let remaining = null;
  let startCounting;
  let stayOnline;
  let truncated = false;
  const disconnect = () => {
    for (const socket of connections) socket.destroy();
  };
  const server = createServer((client) => {
    if (!online) return client.destroy();
    const upstream = createConnection(
      tcp ? { host: "127.0.0.1", port: path } : { path },
    );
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
        if (!online || remaining === null) return;
        if (startCounting?.()) startCounting = undefined;
        if (!startCounting) {
          if (chunk.length >= remaining) {
            truncated = true;
            online = stayOnline;
            if (remaining > 0) client.write(chunk.subarray(0, remaining));
            remaining = null;
            disconnect();
            return;
          }
          remaining -= chunk.length;
        }
        if (!client.write(chunk)) upstream.pause();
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
    truncateAfter(bytes, { when, once = false } = {}) {
      disconnect();
      remaining = bytes;
      startCounting = when;
      stayOnline = once;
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
        rejectUnauthorized: true,
        agent: false,
        signal: AbortSignal.timeout(5000),
      },
      (response) => {
        response.resume();
        if (response.statusCode === 200) resolve();
        else reject(new Error("Synchronization service is not ready."));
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
      email: sync.email ?? `workspace-${isolated.owner}@example.test`,
      hostedToken: sync.hostedToken,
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
    : [
        "setup",
        "resume-setup",
        "replace-key",
        "restore",
        "resume-restore",
        "returning",
      ];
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
  const staged = await lstat(spool);
  assert.ok(
    staged.isFile() && staged.size > 0,
    "Expected a staged publication",
  );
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

async function soleCursorBytes(root) {
  const directory = join(root, "sync-integration-v2");
  const names = (await readdir(directory)).filter((name) =>
    /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/u.test(name),
  );
  assert.equal(
    names.length,
    1,
    "Expected exactly one synchronization checkpoint",
  );
  return readFile(join(directory, names[0]));
}

async function soleCursor(root) {
  return JSON.parse((await soleCursorBytes(root)).subarray(32));
}

async function checkGardenBytes(workspace) {
  assert.deepEqual(
    await readFile(join(workspace, "gate.md")),
    Buffer.from("The garden gate opens at ten.\n"),
  );
}

async function quotaProfileState(root, workspace) {
  const journal = join(root, "sync-mutation-journal");
  const names = await readdir(journal).catch((error) => {
    if (error.code !== "ENOENT") throw error;
    return [];
  });
  const mutations = await Promise.all(
    names
      .filter((name) => /\.(?:pending|publication)$/u.test(name))
      .sort(compareCodeUnits)
      .map(async (name) => [
        name,
        createHash("sha256")
          .update(await readFile(join(journal, name)))
          .digest("hex"),
      ]),
  );
  return {
    cursor: await soleCursor(root),
    mutations,
    tip: await readFile(
      join(workspace, ".situate/history.git/refs/heads/main"),
    ),
    note: await readFile(join(workspace, "gate.md")),
  };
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
  const workingTree = next === "restore" ? join(isolated.root, ".git") : null;
  const outerHead = "ref: refs/heads/main\n";
  if (workingTree) {
    await mkdir(workingTree, { mode: 0o700 });
    await mkdir(join(workingTree, "objects"));
    await mkdir(join(workingTree, "refs"));
    await writeFile(join(workingTree, "HEAD"), outerHead, { flag: "wx" });
  }
  const paths = syncEndpoints(join(isolated.root, ".."), sync);
  const relays = [];
  try {
    for (const path of [paths.api, paths.mail])
      relays.push(await loopbackRelay(path));
    const [api, mail] = relays;
    await checkTls(api.port, sync.ca);
    const runStep = (step, directory, interrupt = false, quotaPhase = "") =>
      phase(executable, {
        ...options,
        args: [`--sync-workspace-smoke=${step}`],
        env: {
          ...options.env,
          SITUATE_SMOKE_ROOT: directory,
          TMPDIR: join(directory, "scratch"),
          SITUATE_SMOKE_INTERRUPT_UPLOAD: interrupt ? "1" : "",
          SITUATE_SMOKE_QUOTA_PHASE: quotaPhase,
        },
        phase: `synchronization ${quotaPhase || step}`,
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
          : step === "resume-restore"
            ? join(isolated.root, "restore")
            : await createSyncProfile(isolated, step, api, mail, sync);
      const interrupt = step === "setup" && resumeFirstUpload;
      if (step === "resume-restore") {
        // The cold cache receives each unit after the client authenticates and stages it.
        const cache = join(directory, "sync-ciphertext-cache-v1");
        api.truncateAfter(1, {
          when: () =>
            existsSync(cache) &&
            readdirSync(cache, { withFileTypes: true }).some(
              (entry) => entry.isFile() && /^[0-9a-f]{64}$/u.test(entry.name),
            ),
          once: true,
        });
      }
      await runStep(step, directory, interrupt);
      if (step === "resume-restore")
        assert.ok(
          api.truncated,
          "The owned relay did not interrupt the download",
        );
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
    if (preserving) await runStep("copy-deletion-reopen", restoredRoot);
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
    assert.match(
      relative(isolated.root, dirname(installed)),
      /^workspace-smoke-[0-9]+$/u,
      "Install did not use an isolated workspace folder outside app data",
    );
    if (!workingTree)
      assert.equal(
        basename(installed),
        preserving ? "Preserved garden" : "Restored garden",
      );
    assert.equal(known[0].name, basename(installed));
    if (workingTree) {
      assert.equal(
        await readFile(join(workingTree, "HEAD"), "utf8"),
        outerHead,
      );
      assert.deepEqual((await readdir(workingTree)).sort(compareCodeUnits), [
        "HEAD",
        "objects",
        "refs",
      ]);
    }
    await checkGardenBytes(installed);
    if (next === "restore") {
      const interrupted = await readFile(
        join(restoredRoot, "interrupted-destination"),
        "utf8",
      );
      assert.equal(installed, join(dirname(interrupted), "Fresh garden"));
      await assert.rejects(lstat(interrupted), { code: "ENOENT" });
    }
    if (next === "restore" || preserving) {
      const original = await soleCursor(setupDirectory);
      const restored = await soleCursor(restoredRoot);
      assert.equal(restored.git_chats, original.git_chats);
      const expected = original.integrated;
      assert.ok(expected?.head, "Expected a confirmed source revision");
      assert.deepEqual(
        restored.integrated,
        expected,
        "The restored revision differs from the confirmed source revision",
      );
    }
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
      const beforePublisher = await quotaProfileState(setupDirectory, source);
      const beforeReceiver = await quotaProfileState(restoredRoot, installed);
      const localNote = join(source, "large-note.bin");
      const unpublished = await readFile(localNote);
      assert.deepEqual(beforeReceiver.mutations, []);
      for (const reason of ["localStorageFull", "snapshotTooLarge"]) {
        await runStep("quota-local", restoredRoot, false, reason);
        assert.deepEqual(
          await quotaProfileState(setupDirectory, source),
          beforePublisher,
          `${reason} changed the publisher's checkpoint, journal, Git tip or note`,
        );
        assert.deepEqual(
          await quotaProfileState(restoredRoot, installed),
          beforeReceiver,
          `${reason} changed the receiver's checkpoint, journal, Git tip or note`,
        );
        assert.deepEqual(await readFile(localNote), unpublished);
        await assert.rejects(lstat(join(installed, "large-note.bin")), {
          code: "ENOENT",
        });
      }
    }
    if (creator === "setup") {
      const records = ".situate/conversations";
      const names = Array.from(
        { length: 85 },
        (_, index) => `garden-${String(index).padStart(2, "0")}`,
      );
      assert.deepEqual(
        (await readdir(join(installed, records))).sort(compareCodeUnits),
        names,
      );
      let historyBytes = 0;
      for (const name of names) {
        for (const record of ["metadata.json", "history.jsonl"]) {
          const restored = await readFile(
            join(installed, records, name, record),
          );
          assert.deepEqual(
            restored,
            await readFile(join(source, records, name, record)),
          );
          if (record === "history.jsonl") historyBytes += restored.length;
        }
      }
      assert.ok(historyBytes > 56 * 1024 * 1024);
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
      const currentName =
        process.platform === "win32" ? "Café (open).md" : 'Café "open"?.md';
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
    if (creator === "setup") {
      // The publisher can checkpoint again after upload. The restored file
      // revision must match, even if the two local workspace tips differ.
      const files = "history.git/refs/situate/files";
      records.push("appearance.json", "keyboard-shortcuts.json", files);
      for (const workspace of [source, installed]) {
        const marker = join(workspace, ".situate");
        const tip = await readFile(
          join(marker, "history.git/refs/heads/main"),
          "utf8",
        );
        assert.match(tip, /^[0-9a-f]{40}\n$/u);
        assert.notEqual(tip, await readFile(join(marker, files), "utf8"));
      }
    }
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
      await runStep("returning", setupDirectory);
      const publisher = JSON.parse(
        await readFile(join(setupDirectory, "workspaces-v1.json")),
      );
      const local = join(setupDirectory, "Local notebook");
      const notebook = publisher.known.find(
        ({ name }) => name === "Local notebook",
      );
      assert.ok(notebook);
      assert.equal(await realpath(notebook.handle), local);
      assert.equal(
        await readFile(join(local, "private.md"), "utf8"),
        "Only in the local notebook",
      );
      await assert.rejects(lstat(join(installed, "private.md")), {
        code: "ENOENT",
      });
      assert.equal(
        api.truncated,
        false,
        "The returning publisher requested snapshot payloads.",
      );
      async function verifyLocalChoice(
        profile,
        workspace,
        replaced,
        priorRecord,
      ) {
        const bindings = join(profile, "sync-bindings-v1");
        const records = (await readdir(bindings)).filter((name) =>
          /^[0-9a-f]{64}\.json$/u.test(name),
        );
        assert.equal(records.length, priorRecord ? 2 : 1);
        const record = priorRecord ?? records[0];
        const originalBinding = await readFile(join(bindings, record));
        const cursor = join(
          profile,
          "sync-integration-v2",
          JSON.parse(originalBinding).id,
        );
        const originalCursor = await readFile(cursor);
        const handoff = join(profile, "sync-smoke.json");
        const original = await readFile(handoff);
        const note = join(workspace, "local-only.md");
        const local = Buffer.from("An edit that was never published.\n");
        await writeFile(note, local, { flag: "wx" });

        api.setOnline(false);
        mail.setOnline(false);
        try {
          await writeFile(
            handoff,
            JSON.stringify({
              ...JSON.parse(original),
              namespace: randomBytes(32).toString("hex"),
            }),
          );
          await runStep(
            replaced ? "previous-folder" : "previous-connection",
            profile,
          );
        } finally {
          await writeFile(handoff, original);
          api.setOnline(true);
          mail.setOnline(true);
        }
        await runStep(
          replaced ? "local-after-folder" : "local-after-previous",
          profile,
        );
        await assert.rejects(lstat(join(bindings, record)), { code: "ENOENT" });
        const archived = (await readdir(bindings)).filter((name) =>
          name.startsWith(`.previous-${record}-`),
        );
        assert.equal(
          archived.length,
          1,
          "Expected the original archived binding",
        );
        assert.deepEqual(
          await readFile(join(bindings, archived[0])),
          originalBinding,
        );
        assert.deepEqual(await readFile(cursor), originalCursor);
        assert.deepEqual(await readFile(note), local);
        console.log(
          "The unavailable connection was retired offline; the original checkpoint and unsynced file survived.",
        );
      }
      await verifyLocalChoice(setupDirectory, source, false);
      const registryFile = join(restoredRoot, "workspaces-v1.json");
      const registry = JSON.parse(await readFile(registryFile));
      registry.restore = [];
      await writeFile(registryFile, JSON.stringify(registry));
      const bindings = join(restoredRoot, "sync-bindings-v1");
      const [record] = (await readdir(bindings)).filter((name) =>
        /^[0-9a-f]{64}\.json$/u.test(name),
      );
      const originalBinding = await readFile(join(bindings, record));
      const { id } = JSON.parse(originalBinding);
      const note = join(installed, "unpublished.md");
      await writeFile(note, "Only in the original", { flag: "wx" });
      const stage = join(restoredRoot, ".sync-workspace-stage-v1");
      const grants = (await readdir(join(restoredRoot, "sync-pins"))).filter(
        (file) => file.endsWith(".pin") && file !== id + ".pin",
      );
      assert.equal(grants.length, 1);
      const grant = basename(grants[0], ".pin");
      // A prior client may have crashed while writing its download selector.
      const legacySelector = join(stage, "download-" + grant);
      const legacyReceipt = join(stage, "install-" + grant, "install-v1.json");
      await mkdir(dirname(legacyReceipt), { mode: 0o700 });
      await writeFile(legacySelector, "incomplete", {
        flag: "wx",
        mode: 0o600,
      });
      await writeFile(
        legacyReceipt,
        JSON.stringify({ name: basename(installed) }),
        { flag: "wx", mode: 0o600 },
      );
      const evidence = [
        legacySelector,
        legacyReceipt,
        join(bindings, record),
        join(restoredRoot, "sync-pins", id + ".pin"),
        join(restoredRoot, "sync-integration-v2", id),
        note,
      ];
      const snapshot = () =>
        Promise.all(evidence.map((file) => readFile(file)));
      await assert.rejects(
        lstat(join(stage, "install-" + id, "install-v1.json")),
        { code: "ENOENT" },
      );
      const before = await snapshot();
      api.setOnline(true);
      await runStep("repeat-restore", restoredRoot);
      const repeated = JSON.parse(await readFile(registryFile));
      assert.equal(repeated.known.length, 2);
      const second = repeated.known.find(
        (entry) => entry.name === "Second garden",
      );
      assert.ok(
        second && repeated.known.some((entry) => entry.id === known[0].id),
      );
      await checkGardenBytes(second.handle);
      await assert.rejects(lstat(join(second.handle, "unpublished.md")), {
        code: "ENOENT",
      });
      assert.deepEqual(await snapshot(), before);
      const secondRecord = (await readdir(bindings)).find(
        (name) => name !== record && /^[0-9a-f]{64}\.json$/u.test(name),
      );
      const sibling = JSON.parse(await readFile(join(bindings, secondRecord)));
      assert.notEqual(sibling.id, id);
      assert.equal(
        sibling.origin.copy,
        JSON.parse(originalBinding).origin.copy,
      );
      await lstat(join(restoredRoot, "sync-integration-v2", sibling.id));
      console.log(
        "Separate download preserved the first folder, pin, cursor and binding.",
      );
      repeated.restore = [];
      await writeFile(registryFile, JSON.stringify(repeated));
      await runStep("open-restored", restoredRoot);
      const reopened = JSON.parse(await readFile(registryFile));
      assert.equal(reopened.known.length, 2);
      assert.deepEqual(reopened.restore, [second]);
      assert.deepEqual(await snapshot(), before);
      reopened.restore = [];
      await writeFile(registryFile, JSON.stringify(reopened));
      const prior = join(dirname(installed), "Prior garden");
      await rename(installed, prior);
      await cp(prior, installed, {
        recursive: true,
        force: false,
        errorOnExist: true,
        verbatimSymlinks: true,
      });
      assert.notEqual((await lstat(installed)).ino, (await lstat(prior)).ino);
      await verifyLocalChoice(restoredRoot, installed, true, record);
      await checkGardenBytes(prior);
      await checkGardenBytes(installed);
    }
  } finally {
    for (const relay of relays.reverse()) await relay.close();
  }
}
