import assert from "node:assert/strict";
import { lstat, mkdir, readFile, realpath, writeFile } from "node:fs/promises";
import { createServer, createConnection } from "node:net";
import { once } from "node:events";
import { join, relative } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { X509Certificate } from "node:crypto";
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

export function syncWorkspaceSteps({ restart = false, deletion } = {}) {
  if (deletion !== undefined) {
    if (restart || !["copy-deletion", "account-deletion"].includes(deletion))
      throw new Error("Invalid synchronization deletion journey.");
    return ["setup", deletion];
  }
  return restart ? ["restart", "restart-restore"] : ["setup", "restore"];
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
  const [creator, next] = syncWorkspaceSteps(journey);
  const paths = syncSocketPaths(join(isolated.root, ".."));
  const relays = [];
  try {
    for (const path of [paths.api, paths.mail])
      relays.push(await loopbackRelay(path));
    const [api, mail] = relays;
    await checkTls(api.port, sync.ca);
    for (const step of [creator, next]) {
      const directory = await createSyncProfile(
        isolated,
        step,
        api,
        mail,
        sync,
      );
      if (step === next) {
        // Requesting another code for the same address has a 60-second cooldown.
        await delay(61000, undefined, { signal: options.signal });
      }
      await phase(executable, {
        ...options,
        args: [`--sync-workspace-smoke=${step}`],
        env: { ...options.env, SITUATE_SMOKE_ROOT: directory },
        phase: `synchronization ${step}`,
        timeout: 170000,
      });
    }
    const source = join(isolated.root, creator, "Garden");
    await checkGardenBytes(source);
    if (journey.deletion) return;
    const restoredRoot = join(isolated.root, next);
    const { known, restore } = JSON.parse(
      await readFile(join(restoredRoot, "workspaces-v1.json"), "utf8"),
    );
    assert.equal(
      known.length,
      1,
      "Expected one restored workspace in the registry",
    );
    assert.deepEqual(restore, known, "The restored workspace was not opened");
    const installed = await realpath(known[0].handle);
    assert.match(
      relative(isolated.root, installed),
      /^workspace-smoke-[0-9]+\/Restored garden$/,
      "Install did not use an isolated workspace folder outside app data",
    );
    assert.equal(known[0].name, "Restored garden");
    await checkGardenBytes(installed);
    for (const record of ["workspace.json", "localization.json"]) {
      assert.deepEqual(
        await readFile(join(installed, ".situate", record)),
        await readFile(join(source, ".situate", record)),
      );
    }
  } finally {
    for (const relay of relays.reverse()) await relay.close();
  }
}
