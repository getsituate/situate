import assert from "node:assert/strict";
import { lstat, mkdir, readFile, realpath, writeFile } from "node:fs/promises";
import { createServer, createConnection } from "node:net";
import { once } from "node:events";
import { join, relative, isAbsolute } from "node:path";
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
  const server = createServer((client) => {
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
    client.pipe(upstream).pipe(client);
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  return {
    port: server.address().port,
    async close() {
      for (const socket of connections) socket.destroy();
      await new Promise((resolve, reject) =>
        server.close((error) => (error ? reject(error) : resolve())),
      );
    },
  };
}

function checkTls(port, der) {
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

export async function runSyncWorkspaceSmoke(
  executable,
  options,
  isolated,
  sync,
  phase,
) {
  validateSyncHandoff(sync);
  const paths = syncSocketPaths(join(isolated.root, ".."));
  const relays = [];
  try {
    for (const path of [paths.api, paths.mail])
      relays.push(await loopbackRelay(path));
    const [api, mail] = relays;
    await checkTls(api.port, sync.ca);
    for (const step of ["setup", "restore"]) {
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
      if (step === "restore") {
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
    const restoredRoot = join(isolated.root, "restore");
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
    const child = relative(restoredRoot, installed);
    assert.ok(
      child && !isAbsolute(child) && !child.startsWith(".."),
      "Install escaped the disposable restore directory",
    );
    assert.equal(known[0].name, "Restored garden");
    const source = join(isolated.root, "setup", "Garden");
    for (const workspace of [source, installed]) {
      assert.equal(
        await readFile(join(workspace, "gate.md"), "utf8"),
        "The garden gate opens at ten.\n",
      );
    }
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
