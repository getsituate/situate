import assert from "node:assert/strict";
import { readFile, realpath } from "node:fs/promises";
import { dirname, join } from "node:path";
import { runSmokePhase } from "./native-smoke-runtime.mjs";
import { validateSyncHandoff } from "./native-smoke-sync-handoff.mjs";
import { runSyncPairSmoke } from "./native-smoke-sync-pair.mjs";
import { checkTls, runSyncWorkspaceSmoke } from "./native-smoke-sync.mjs";

assert.equal(process.platform, "win32");
const [journey] = process.argv.slice(2);
assert.ok(["setup", "ongoing", "reconnect"].includes(journey));
const owner = process.env.SITUATE_SMOKE_OWNER;
assert.match(owner, /^[a-f0-9]{8}-(?:[a-f0-9]{4}-){3}[a-f0-9]{12}$/);
const root = process.env.SITUATE_SMOKE_ROOT;
const run = dirname(root);
const executable = join(run, "client", "situate-client.exe");
for (const path of [root, executable]) assert.equal(await realpath(path), path);
assert.equal(await readFile(join(root, ".smoke-owner"), "utf8"), owner);
let input = "";
for await (const chunk of process.stdin) {
  input += chunk;
  if (input.length > 8192) throw new Error("Oversized service configuration.");
}
const sync = validateSyncHandoff(JSON.parse(input));
await checkTls(sync.apiPort, sync.ca);
const controller = new AbortController();
const stop = () => controller.abort();
process.once("SIGINT", stop);
process.once("SIGTERM", stop);
try {
  const { signal } = controller;
  if (journey === "setup") {
    await runSyncWorkspaceSmoke(
      executable,
      { signal },
      { root, owner },
      sync,
      runSmokePhase,
    );
  } else {
    await runSyncPairSmoke(executable, {
      signal,
      syncPair: { root, owner, sync, reconnectOnly: journey === "reconnect" },
    });
  }
} finally {
  process.off("SIGINT", stop);
  process.off("SIGTERM", stop);
}
