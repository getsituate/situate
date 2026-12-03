import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { once } from "node:events";
import { lstat, readFile, realpath } from "node:fs/promises";
import { createServer } from "node:net";
import { dirname, join, relative } from "node:path";
import { runSmokePhase } from "./native-smoke-runtime.mjs";
import {
  syncSocketPaths,
  validateSyncHandoff,
} from "./native-smoke-sync-handoff.mjs";
import {
  checkTls,
  createSyncProfile,
  loopbackRelay,
} from "./native-smoke-sync.mjs";

const receiverEdit = "The garden gate opens at dawn.\n";
const publisherEdit = "The garden gate opens at noon.\n";
const afterResolution = "A new note after the conflict.\n";
const frostSha256 =
  "c6b153c4a9fac040f6475ae13f4812c7e030c2fadf5049a6e510a64b5b74aacc";
const afterStop = "This note stays on the publishing device and synced copy.\n";

async function verifyNewDirectory(workspace) {
  const root = join(workspace, "greenhouse");
  assert.ok((await lstat(root)).isDirectory());
  const path = join(root, "soil.txt");
  assert.ok((await lstat(path)).isFile());
  assert.deepEqual(await readFile(path), Buffer.from("Seedlings · 水\n"));
}

// Use the guest's private owner directory and keep comparison codes in memory.
export async function pairBridge(
  path,
  receiverRelay,
  { verifyOffline, verifyDirectoryAbsent, verifyDirectoryReceived },
) {
  const messages = new Map();
  const codes = new Map();
  const sockets = new Set();
  let matched = "";
  const reference = "[0-9a-f]{32}";
  const fields = {
    references: ["publisher", new RegExp(`^${reference}:${reference}$`)],
    offer: ["receiver", new RegExp(`^${reference}:[0-9a-f]{64}$`)],
    binding: ["receiver", /^[a-f0-9-]{36}$/],
    offline: ["receiver", /^1$/],
    following: ["publisher", /^1$/],
    transfer: ["receiver", /^1$/],
    online: ["receiver", /^1$/],
    directoryReady: ["receiver", /^1$/],
    directory: ["publisher", /^[0-9a-f]{40}$/],
    directoryApplied: ["receiver", /^1$/],
    conflictOffline: ["receiver", /^1$/],
    receiverEdited: ["receiver", /^1$/],
    publisherEdited: ["publisher", /^1$/],
    conflictOnline: ["receiver", /^1$/],
    resolutionSent: ["receiver", /^1$/],
    continued: ["publisher", /^1$/],
    stopped: ["receiver", /^1$/],
    last: ["publisher", /^1$/],
    reopenPaused: ["receiver", /^1$/],
  };
  async function exchange(line) {
    const [role, key, value, ...extra] = line.split(" ");
    if (!["publisher", "receiver"].includes(role) || extra.length) return "!";
    if (key === "matched" && !value) return matched;
    if (key === "code" && /^[0-9A-F]{4}-[0-9A-F]{4}$/.test(value ?? "")) {
      if (matched || codes.has(role)) return "!";
      codes.set(role, value);
      if (codes.size === 2) {
        matched =
          codes.get("publisher") === codes.get("receiver") ? "yes" : "!";
        codes.clear();
      }
      return "";
    }
    if (!Object.hasOwn(fields, key)) return "!";
    if (value === undefined) return messages.get(key) ?? "";
    const [writer, pattern] = fields[key];
    if (role !== writer || !pattern.test(value) || messages.has(key))
      return "!";
    if (key === "offline") receiverRelay.setOnline(false);
    if (key === "transfer") {
      if (!messages.has("offline") || !messages.has("following")) return "!";
      receiverRelay.truncateAfter(64 * 1024);
    }
    if (key === "online") {
      if (!messages.has("transfer") || !receiverRelay.truncated) return "!";
      await verifyOffline();
      receiverRelay.setOnline(true);
    }
    if (key === "directoryReady") {
      if (!messages.has("online")) return "!";
      await verifyDirectoryAbsent();
    }
    if (key === "directory" && !messages.has("directoryReady")) return "!";
    if (key === "directoryApplied") {
      if (!messages.has("directory")) return "!";
      await verifyDirectoryReceived();
    }
    const requires = {
      conflictOffline: "directoryApplied",
      receiverEdited: "conflictOffline",
      publisherEdited: "receiverEdited",
      conflictOnline: "publisherEdited",
      resolutionSent: "conflictOnline",
      continued: "resolutionSent",
      stopped: "continued",
    };
    if (Object.hasOwn(requires, key) && !messages.has(requires[key]))
      return "!";
    if (key === "conflictOffline") receiverRelay.setOnline(false);
    if (key === "conflictOnline") receiverRelay.setOnline(true);
    messages.set(key, value);
    return "";
  }
  const server = createServer({ allowHalfOpen: true }, (socket) => {
    sockets.add(socket);
    socket.on("error", () => socket.destroy());
    socket.once("close", () => sockets.delete(socket));
    socket.setTimeout(3000, () => socket.destroy());
    let input = "";
    socket.setEncoding("utf8");
    socket.on("data", (chunk) => {
      input += chunk;
      if (input.length > 180) return socket.destroy();
    });
    socket.once("end", async () => {
      const output = await exchange(input).catch(() => "!");
      socket.end(output);
    });
  });
  server.listen(path);
  await once(server, "listening");
  return {
    async close() {
      for (const socket of sockets) socket.destroy();
      await new Promise((resolve, reject) => {
        server.close((error) => (error ? reject(error) : resolve()));
      });
    },
  };
}

async function receiverWorkspace(root) {
  const { known, restore } = JSON.parse(
    await readFile(join(root, "receiver", "workspaces-v1.json"), "utf8"),
  );
  assert.equal(
    known.length,
    1,
    "Expected one paired workspace in the registry",
  );
  assert.deepEqual(restore, known, "Paired workspace is not open");
  assert.equal(known[0].name, "Paired garden");
  const installed = await realpath(known[0].handle);
  assert.match(
    relative(root, installed),
    /^workspace-smoke-[0-9]+\/Paired garden$/,
  );
  return installed;
}

export async function runSyncPairSmoke(executable, { syncPair, signal }) {
  const { root, owner, sync } = syncPair;
  validateSyncHandoff(sync);
  const paths = syncSocketPaths(join(root, ".."));
  const resources = [];
  const relay = async (path) => {
    const resource = await loopbackRelay(path);
    resources.push(resource);
    return resource;
  };
  const controller = new AbortController();
  const lifetime = signal
    ? AbortSignal.any([signal, controller.signal])
    : controller.signal;
  let closed;
  try {
    const publisher = await relay(paths.api);
    const receiver = await relay(paths.api);
    const mail = await relay(paths.mail);
    const bridge = await pairBridge(
      join(dirname(paths.api), "pair.sock"),
      receiver,
      {
        verifyOffline: async () => {
          const installed = await receiverWorkspace(root);
          await assert.rejects(lstat(join(installed, "frost.md")), {
            code: "ENOENT",
          });
        },
        verifyDirectoryAbsent: async () => {
          const installed = await receiverWorkspace(root);
          await assert.rejects(lstat(join(installed, "greenhouse")), {
            code: "ENOENT",
          });
        },
        verifyDirectoryReceived: async () => {
          await verifyNewDirectory(await receiverWorkspace(root));
        },
      },
    );
    resources.push(bridge);
    await Promise.all(
      [publisher, receiver].map(({ port }) => checkTls(port, sync.ca)),
    );
    const profiles = await Promise.all([
      createSyncProfile({ root, owner }, "publisher", publisher, mail, sync),
      createSyncProfile({ root, owner }, "receiver", receiver, mail, sync),
    ]);
    const launch = (role, directory) =>
      runSmokePhase(executable, {
        args: [`--sync-workspace-smoke=${role}`],
        env: { SITUATE_SMOKE_ROOT: directory },
        phase: `synchronization ${role}`,
        timeout: 310000,
        signal: lifetime,
      });
    const owned = [
      launch("publisher", profiles[0]),
      launch("receiver", profiles[1]),
    ];
    try {
      await Promise.all(owned);
    } finally {
      controller.abort();
      await Promise.allSettled(owned);
    }
    const source = join(root, "publisher", "Garden");
    const installed = await receiverWorkspace(root);
    for (const workspace of [source, installed]) {
      assert.deepEqual(
        await readFile(join(workspace, "gate.md")),
        Buffer.from(receiverEdit),
      );
      assert.deepEqual(
        await readFile(join(workspace, "gate (Conflict copy).md")),
        Buffer.from(publisherEdit),
      );
      await assert.rejects(
        lstat(join(workspace, "gate (Conflict copy 2).md")),
        { code: "ENOENT" },
      );
      assert.deepEqual(
        await readFile(join(workspace, "continued.md")),
        Buffer.from(afterResolution),
      );
      await verifyNewDirectory(workspace);
      const frost = await readFile(join(workspace, "frost.md"));
      assert.equal(
        createHash("sha256").update(frost).digest("hex"),
        frostSha256,
      );
    }
    assert.ok(
      (await readFile(join(source, "pruning.md"))).equals(
        Buffer.from(afterStop),
      ),
    );
    await assert.rejects(lstat(join(installed, "pruning.md")), {
      code: "ENOENT",
    });
    for (const record of ["workspace.json", "localization.json"]) {
      assert.deepEqual(
        await readFile(join(installed, ".situate", record)),
        await readFile(join(source, ".situate", record)),
      );
    }
  } finally {
    closed = await Promise.allSettled(
      resources.reverse().map(async (resource) => resource.close()),
    );
  }
  for (const result of closed) {
    if (result.status === "rejected") throw result.reason;
  }
}
