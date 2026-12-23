import assert from "node:assert/strict";
import { createHash, randomBytes } from "node:crypto";
import { once } from "node:events";
import {
  lstat,
  readdir,
  readFile,
  realpath,
  rename,
  writeFile,
} from "node:fs/promises";
import { createServer } from "node:net";
import { dirname, join, relative } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import {
  fiveYearEdits,
  scaleFields,
  scaleResults,
  scaleRounds,
  seedHistory,
  seedScale,
} from "./native-smoke-sync-aging.mjs";
import { runSmokePhase } from "./native-smoke-runtime.mjs";
import {
  compareCodeUnits,
  syncEndpoints,
  readSyncHandoff,
  validateSyncHandoff,
} from "./native-smoke-sync-handoff.mjs";
import {
  checkTls,
  createSyncProfile,
  loopbackRelay,
} from "./native-smoke-sync.mjs";

const oneSidedGate =
  "The garden gate opens at noon.\nBeds need mulch.\nSeedlings need shade.\nThe gate closes at six.\n";
const mergedGate =
  "The garden gate opens at nine.\nBeds need mulch.\nSeedlings need shade.\nThe gate closes at eight.\n";
const primaryPath = "garden-plan.md";
const copyPath = "garden-plan (Conflict copy).md";
const originalId = "83901d28-121a-4f08-a0c5-406aad7c7c17";
const taskId =
  "[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[89ab][0-9a-f]{3}-[0-9a-f]{12}";
const taskBytes = (title, id) =>
  Buffer.from(
    `---\nsituate-id: 'cd906f2c-d76e-4927-bb88-8ad0fa2b6101'\nowner: garden\n---\n\n- [ ] ${title} <!-- situate-task-id: ${id} -->\n[Task](situate:${id})\n`,
  );
const afterResolution = "A new note after the conflict.\n";
const frostSha256 =
  "c6b153c4a9fac040f6475ae13f4812c7e030c2fadf5049a6e510a64b5b74aacc";
const afterStop = "Prune the apple tree this weekend.\n";
const stoppedEdit = "A new note after the conflict. Check the frost cover.\n";
const offlineNotePath = "before-closing.md";
const offlineNote = Buffer.from("Check on the seedlings before the evening.\n");
const waitClosePath = "water-before-closing.md";
const waitCloseNote = "Water the seedlings tomorrow morning.\n";

async function verifyNewDirectory(workspace) {
  const root = join(workspace, "greenhouse");
  assert.ok((await lstat(root)).isDirectory());
  const path = join(root, "soil.txt");
  assert.ok((await lstat(path)).isFile());
  assert.deepEqual(await readFile(path), Buffer.from("Seedlings · 水\n"));
}

export async function verifyPairResolution(source, installed) {
  const expectedPaths = [copyPath, primaryPath, "gate.md"];
  let receivedCopy;
  for (const workspace of [source, installed]) {
    const names = await readdir(workspace);
    assert.deepEqual(
      names
        .filter((name) =>
          /^(gate|schedule|garden-plan|review-plan)/u.test(name),
        )
        .sort(compareCodeUnits),
      expectedPaths,
    );
    assert.deepEqual(
      await readFile(join(workspace, "gate.md")),
      Buffer.from(mergedGate),
    );
    assert.deepEqual(
      await readFile(join(workspace, primaryPath)),
      taskBytes("Plan winter beds", originalId),
    );
    const copy = await readFile(join(workspace, copyPath));
    const id = copy
      .toString("utf8")
      .match(new RegExp(`<!-- situate-task-id: (${taskId}) -->`, "u"))?.[1];
    assert.ok(id && id !== originalId);
    assert.deepEqual(copy, taskBytes("Plan spring beds", id));
    if (receivedCopy) assert.deepEqual(copy, receivedCopy);
    receivedCopy = copy;
  }
}

// Use the guest's private owner directory and keep comparison codes in memory.
export async function pairBridge(
  path,
  { publisher, receiver },
  {
    authorization,
    measureChat,
    scale,
    reconnectOnly,
    hosted = false,
    verifyDenied,
    verifyOffline,
    verifyOfflineClose,
    verifyDirectoryAbsent,
    verifyDirectoryReceived,
    verifyWriteReceived,
    observeReconnect,
    observeWaitClose,
    signOutPending,
  },
) {
  const messages = new Map();
  const sockets = new Set();
  let comparison;
  const reference = "[0-9a-f]{32}";
  const attempt = "[0-9a-f]{64}";
  const request = new RegExp(`^${attempt}$`, "u");
  const offer = new RegExp(`^${reference}:${attempt}$`, "u");
  const anchors = /^[0-9a-f]{40}:[0-9a-f]{40}$/u;
  const bindingId = /^[a-f0-9-]{36}$/u;
  const authorizationFields = {
    ownerBase: ["publisher", bindingId, "offer"],
    peerBase: ["receiver", bindingId, "offer"],
    signedOut: ["receiver", /^1$/, "ownerBase", "peerBase"],
    ownerLost: ["publisher", /^1$/, "signedOut"],
    peerLost: ["receiver", /^1$/, "signedOut"],
    ownerRenewed: ["publisher", /^1$/, "ownerLost", "peerLost"],
    peerRenewed: ["receiver", /^1$/, "ownerRenewed"],
    remoteSignOut: ["publisher", /^1$/, "peerRenewed"],
    peerTried: ["receiver", /^1$/, "remoteSignOut"],
    ownerWrote: ["publisher", /^1$/, "peerTried"],
    peerBlocked: ["receiver", /^1$/, "ownerWrote"],
    peerResumed: ["receiver", /^1$/, "peerBlocked"],
    ownerReceived: ["publisher", /^1$/, "peerResumed"],
    ...(scale && scaleFields()),
    ...(measureChat && {
      chatReady: ["publisher", /^1$/, "ownerReceived"],
      chatSent: ["receiver", /^[1-9][0-9]{12}$/u, "chatReady"],
      chatRead: ["publisher", /^1$/, "chatSent"],
      turnSent: ["receiver", /^[1-9][0-9]{12}$/u, "chatRead"],
      turnRead: ["publisher", /^1$/, "turnSent"],
    }),
  };
  const fields = {
    references: ["publisher", new RegExp(`^${reference}:${reference}$`)],
    deniedOffer: ["receiver", offer],
    awaitDenial: ["publisher", request],
    denied: ["receiver", request],
    denialSeen: ["publisher", request],
    offer: ["receiver", offer],
    restoredOffline: ["receiver", /^1$/u],
    restoredOnline: ["receiver", /^1$/u],
    restoredUpload: ["receiver", /^[0-9a-f]{40}$/u],
    restoredReceived: ["publisher", /^1$/u],
    binding: ["receiver", bindingId],
    closeOffline: ["receiver", /^[1-9][0-9]{12}$/u],
    offlineClosed: ["receiver", /^1$/],
    offlineReopen: ["receiver", /^1$/],
    offlineSynced: ["receiver", /^1$/],
    offline: ["receiver", /^1$/],
    following: ["publisher", /^1$/],
    transfer: ["receiver", /^1$/],
    online: ["receiver", /^1$/],
    directoryReady: ["receiver", /^1$/],
    directory: ["publisher", /^[0-9a-f]{40}$/],
    directoryApplied: ["receiver", /^1$/],
    writePublished: ["publisher", /^1$/],
    conflictOffline: ["receiver", /^1$/],
    receiverEdited: ["receiver", anchors],
    publisherOnline: ["publisher", /^1$/],
    publisherEdited: ["publisher", anchors],
    conflictOnline: ["receiver", /^1$/],
    resolutionSent: ["receiver", new RegExp(`^${taskId}$`, "u")],
    continued: ["publisher", /^1$/],
    firstMixOffline: ["receiver", /^1$/],
    firstMixNote: ["publisher", /^1$/],
    firstMixChat: ["receiver", /^1$/],
    firstMixHead: ["receiver", /^1$/],
    firstMixMerged: ["publisher", /^1$/],
    nextMixOffline: ["receiver", /^1$/],
    nextMixNote: ["publisher", /^1$/],
    nextMixChat: ["receiver", /^1$/],
    nextMixHead: ["publisher", /^1$/],
    nextMixMerged: ["receiver", /^1$/],
    settingsHead: ["publisher", /^1$/],
    settingsApplied: ["receiver", /^1$/],
    continuedChat: ["receiver", /^1$/],
    chatApplied: ["publisher", /^1$/],
    pluginHead: ["publisher", /^1$/],
    pluginApplied: ["receiver", /^1$/],
    pluginRevision: ["publisher", /^1$/],
    revisionSeen: ["receiver", /^1$/],
    scheduleHead: ["publisher", /^1$/],
    scheduleSeen: ["receiver", /^1$/],
    draftReady: ["receiver", /^[1-9][0-9]{12}$/u],
    draftOnline: ["publisher", /^1$/],
    draftHead: ["publisher", /^1$/],
    receiveHead: ["publisher", /^1$/],
    draftStored: ["receiver", /^1$/],
    draftNewHead: ["publisher", /^1$/],
    draftUpdated: ["receiver", /^1$/],
    stopped: ["receiver", /^1$/],
    last: ["publisher", /^1$/],
    reopenPaused: ["receiver", /^1$/],
    reconnectCancel: ["receiver", /^1$/],
    reconnectReady: ["publisher", /^1$/],
    reconnected: ["receiver", /^1$/],
    readyToWait: ["publisher", /^1$/],
    waitCloseOffline: ["receiver", /^[1-9][0-9]{12}$/u],
    waitCloseOnline: ["receiver", /^1$/],
    waitCloseDone: ["receiver", /^1$/],
    unreadableSync: ["receiver", /^1$/],
    unreadableClosed: ["receiver", /^1$/],
    signOutOffline: ["receiver", /^1$/],
    signOutOnline: ["receiver", /^1$/],
    signOutDone: ["receiver", /^1$/],
  };
  async function exchange(line) {
    const [role, key, value, ...extra] = line.split(" ");
    if (!["publisher", "receiver"].includes(role) || extra.length) return "!";
    if (key === "authorization" && !value) return authorization ? "1" : "";
    if (key === "reconnectOnly" && !value) return reconnectOnly ? "1" : "";
    if (scale && key === "opening" && role === "receiver" && !value)
      return [...scaleRounds].findLast((k) => messages.has("open" + k)) ?? "";
    if (Object.hasOwn(authorizationFields, key)) {
      if (!authorization) return "!";
      if (value === undefined) return messages.get(key) ?? "";
      const [writer, pattern, ...requires] = authorizationFields[key];
      if (
        role !== writer ||
        !pattern.test(value) ||
        messages.has(key) ||
        requires.some((field) => !messages.has(field)) ||
        comparison?.matched !== "yes"
      )
        return "!";
      await authorization(key, role, value);
      messages.set(key, value);
      return "";
    }
    if (
      key === "signOutCleared" &&
      role === "receiver" &&
      value === undefined &&
      messages.has("signOutOnline")
    )
      return (await signOutPending()) ? "" : "1";
    if (key === "receiveCut")
      return role === "publisher" && value === undefined
        ? (messages.get(key) ?? "")
        : "!";
    if (key === "matched")
      return comparison && comparison.id === value ? comparison.matched : "!";
    if (key === "code") {
      const [id, code, trailing] = (value ?? "").split(":");
      if (
        !comparison ||
        comparison.id !== id ||
        trailing !== undefined ||
        !/^[0-9A-F]{4}-[0-9A-F]{4}$/u.test(code ?? "") ||
        comparison.matched ||
        comparison.codes.has(role)
      )
        return "!";
      const codes = comparison.codes;
      codes.set(role, code);
      if (codes.size === 2) {
        comparison.matched =
          codes.get("publisher") === codes.get("receiver") ? "yes" : "!";
        codes.clear();
      }
      return "";
    }
    if (!key || key.length > 16 || !Object.hasOwn(fields, key)) return "!";
    if (value === undefined) return messages.get(key) ?? "";
    const [writer, pattern] = fields[key];
    if (role !== writer || !pattern.test(value) || messages.has(key))
      return "!";
    if (key === "deniedOffer" || key === "offer") {
      const [requester, id] = value.split(":");
      const approver = messages.get("references")?.split(":")[1];
      if (!approver || requester === approver) return "!";
      if (key === "offer") {
        const [previousRequester, previousId] =
          messages.get("deniedOffer")?.split(":") ?? [];
        if (
          !messages.has("denialSeen") ||
          requester !== previousRequester ||
          id === previousId
        )
          return "!";
      }
      comparison = { id, codes: new Map(), matched: "" };
    }
    if (
      key === "awaitDenial" &&
      (comparison?.id !== value || comparison.matched !== "yes")
    )
      return "!";
    if (key === "denied") {
      if (messages.get("awaitDenial") !== value) return "!";
      await verifyDenied();
    }
    if (key === "denialSeen" && messages.get("denied") !== value) return "!";
    if (key === "offline") {
      if (
        authorization ||
        !messages.has("offer") ||
        comparison?.matched !== "yes"
      )
        return "!";
    }
    if (key === "transfer") {
      if (!messages.has("offline") || !messages.has("following")) return "!";
      receiver.truncateAfter(64 * 1024);
    }
    if (key === "online") {
      if (!messages.has("transfer") || !receiver.truncated) return "!";
      await verifyOffline();
      receiver.setOnline(true);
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
      restoredOffline: "offer",
      restoredOnline: "restoredOffline",
      restoredUpload: "restoredOnline",
      restoredReceived: "restoredUpload",
      binding: "restoredReceived",
      closeOffline: "binding",
      offlineClosed: "closeOffline",
      offlineReopen: "offlineClosed",
      offlineSynced: "offlineReopen",
      offline: "offlineSynced",
      writePublished: "directoryApplied",
      conflictOffline: "writePublished",
      receiverEdited: "conflictOffline",
      publisherOnline: "receiverEdited",
      publisherEdited: "publisherOnline",
      conflictOnline: "publisherEdited",
      resolutionSent: "conflictOnline",
      continued: hosted
        ? "restoredReceived"
        : reconnectOnly
          ? "binding"
          : "resolutionSent",
      firstMixOffline: "continued",
      firstMixNote: "firstMixOffline",
      firstMixChat: "firstMixNote",
      firstMixHead: "firstMixChat",
      firstMixMerged: "firstMixHead",
      nextMixOffline: "firstMixMerged",
      nextMixNote: "nextMixOffline",
      nextMixChat: "nextMixNote",
      nextMixHead: "nextMixChat",
      nextMixMerged: "nextMixHead",
      settingsHead: "nextMixMerged",
      settingsApplied: "settingsHead",
      continuedChat: "settingsApplied",
      chatApplied: "continuedChat",
      pluginHead: "chatApplied",
      pluginApplied: "pluginHead",
      pluginRevision: "pluginApplied",
      revisionSeen: "pluginRevision",
      scheduleHead: "revisionSeen",
      scheduleSeen: "scheduleHead",
      draftReady: "scheduleSeen",
      draftOnline: "draftReady",
      draftHead: "draftOnline",
      receiveHead: "receiveCut",
      draftStored: "receiveHead",
      draftNewHead: "draftStored",
      draftUpdated: "draftNewHead",
      stopped: reconnectOnly ? "continued" : "draftUpdated",
      last: "stopped",
      reopenPaused: "last",
      reconnectCancel: "reopenPaused",
      reconnectReady: "reconnectCancel",
      reconnected: "reconnectReady",
      readyToWait: "reconnected",
      waitCloseOffline: "readyToWait",
      waitCloseOnline: "waitCloseOffline",
      waitCloseDone: "waitCloseOnline",
      unreadableSync: "waitCloseDone",
      unreadableClosed: "unreadableSync",
      signOutOffline: "unreadableClosed",
      signOutOnline: "signOutOffline",
      signOutDone: "signOutOnline",
    };
    if (Object.hasOwn(requires, key) && !messages.has(requires[key]))
      return "!";
    if (hosted && (key === "restoredOffline" || key === "restoredOnline"))
      publisher.setOnline(key === "restoredOnline");
    if (["restoredOffline", "closeOffline", "offline"].includes(key))
      receiver.setOnline(false);
    if (key === "offlineClosed") await verifyOfflineClose();
    if (key === "restoredOnline" || key === "offlineReopen")
      receiver.setOnline(true);
    if (key === "conflictOffline") {
      await verifyWriteReceived();
      receiver.setOnline(false);
      publisher.setOnline(false);
    }
    if (key === "firstMixOffline" || key === "nextMixOffline") {
      receiver.setOnline(false);
      publisher.setOnline(false);
    }
    if (["publisherOnline", "firstMixHead", "nextMixChat"].includes(key))
      publisher.setOnline(true);
    if (["conflictOnline", "firstMixChat", "nextMixHead"].includes(key))
      receiver.setOnline(true);
    if (key === "draftReady") publisher.setOnline(false);
    if (key === "draftOnline") publisher.setOnline(true);
    if ((key === "stopped" && observeReconnect) || key === "reconnectReady") {
      if (!observeReconnect) return "!";
      try {
        await observeReconnect(
          key,
          messages.get("binding"),
          messages.get("references").split(":")[0],
        );
      } catch (error) {
        console.error(`Reconnect checkpoint ${key}: ${error.message}`);
        return "!";
      }
    }
    if (key === "readyToWait" && !reconnectOnly) return "!";
    if (key === "signOutOffline") receiver.setOnline(false);
    if (key === "signOutOnline") {
      if (!(await signOutPending())) return "!";
      receiver.setOnline(true);
    }
    if (key === "signOutDone" && (await signOutPending())) return "!";
    if (
      [
        "waitCloseOffline",
        "waitCloseOnline",
        "waitCloseDone",
        "unreadableSync",
        "unreadableClosed",
      ].includes(key)
    ) {
      if (!reconnectOnly || !observeWaitClose) return "!";
      try {
        await observeWaitClose(key, value);
      } catch (error) {
        console.error(`Close checkpoint ${key}: ${error.message}`);
        return "!";
      }
      if (key === "waitCloseOffline") receiver.setOnline(false);
      if (key === "waitCloseOnline") receiver.setOnline(true);
    }
    messages.set(key, value);
    return "";
  }
  // Windows has no UnixStream half-close. Authenticate the loopback bridge per run.
  const token = path === undefined ? randomBytes(32).toString("hex") : "";
  const server = createServer({ allowHalfOpen: true }, (socket) => {
    sockets.add(socket);
    socket.on("error", () => socket.destroy());
    socket.once("close", () => sockets.delete(socket));
    socket.setTimeout(3000, () => socket.destroy());
    let input = "";
    socket.setEncoding("utf8");
    socket.on("data", (chunk) => {
      input += chunk;
      if (input.length > 180 + token.length) return socket.destroy();
    });
    socket.once("end", async () => {
      if (!input.startsWith(token)) return socket.end("!");
      const output = await exchange(input.slice(token.length)).catch(() => "!");
      socket.end(output);
    });
  });
  if (token) server.listen(0, "127.0.0.1");
  else server.listen(path);
  await once(server, "listening");
  return {
    loopback: token ? `${server.address().port}:${token}` : undefined,
    verifyAuthorizationComplete() {
      if (scale) {
        const metrics = scaleResults(messages);
        console.log(
          "SITUATE_SMOKE_PROGRESS " +
            JSON.stringify({
              stage: "aging-load-ms",
              details: { profile: scale, metrics },
            }),
        );
        assert.ok(
          Object.values(metrics).every((m) => m.pass),
          "Load p95 exceeded a strict latency limit",
        );
      }
      assert.ok(
        messages.has(measureChat ? "turnRead" : "ownerReceived"),
        "The reauthenticated device did not finish its final check",
      );
    },
    interruptedReceive() {
      const binding = messages.get("binding");
      const time = messages.get("draftReady");
      assert.ok(binding && time);
      return { binding, time: Number(time) };
    },
    async advanceInterruptedReceive(signal) {
      assert.ok(messages.has("draftHead") && !messages.has("receiveCut"));
      messages.set("receiveCut", "1");
      const deadline = performance.now() + 45000;
      while (!messages.has("receiveHead")) {
        assert.ok(
          performance.now() < deadline,
          "No publication during the receive interruption",
        );
        await delay(75, undefined, { signal });
      }
    },
    async close() {
      for (const socket of sockets) socket.destroy();
      await new Promise((resolve, reject) => {
        server.close((error) => (error ? reject(error) : resolve()));
      });
    },
  };
}

async function receiverWorkspace(root, expectedOpen = true) {
  const { known, restore } = JSON.parse(
    await readFile(join(root, "receiver", "workspaces-v1.json"), "utf8"),
  );
  assert.equal(
    known.length,
    1,
    "Expected one paired workspace in the registry",
  );
  assert.deepEqual(
    restore,
    expectedOpen ? known : [],
    "Unexpected paired workspace open state",
  );
  assert.equal(known[0].name, "Paired garden");
  const installed = await realpath(known[0].handle);
  assert.equal(installed, join(dirname(installed), "Paired garden"));
  assert.match(relative(root, dirname(installed)), /^workspace-smoke-[0-9]+$/);
  return installed;
}

function reconnectObservations(root) {
  const source = join(root, "publisher", "Garden");
  const expectText = async (workspace, path, text) =>
    assert.equal(await readFile(join(workspace, path), "utf8"), text);
  const destinations = async () => {
    const parents = (await readdir(root)).filter((name) =>
      /^workspace-smoke-[0-9]+$/u.test(name),
    );
    return await Promise.all(
      parents
        .sort(compareCodeUnits)
        .map(async (name) => [
          name,
          (await readdir(join(root, name))).sort(compareCodeUnits),
        ]),
    );
  };
  const pin = async (role, copy, binding) => {
    const directory = join(root, role, "sync-pins");
    const names = (await readdir(directory)).filter((name) =>
      name.endsWith(".pin"),
    );
    const selected = binding ? `${binding}.pin` : names[0];
    if (binding) {
      assert.equal(names.length, 2, "Expected device access and a folder pin");
      assert.ok(names.includes(selected));
      const grant = await readFile(
        join(
          directory,
          names.find((name) => name !== selected),
        ),
      );
      assert.equal(grant.subarray(73, 89).toString("hex"), copy);
    } else assert.equal(names.length, 1, "Expected one publisher pin");
    const bytes = await readFile(join(directory, selected));
    assert.equal(bytes.length, 262);
    assert.ok(bytes.subarray(0, 9).equals(Buffer.from("SITSYNP\0\x01")));
    // Pin v1 places the copy in the scope and the key reference before the checksum.
    assert.equal(bytes.subarray(73, 89).toString("hex"), copy);
    const keyRef = bytes.subarray(-36, -20);
    assert.ok(
      keyRef.some((byte) => byte !== 0),
      "Expected a stored content key reference",
    );
    return {
      bytes,
      scopeAndGenesis: bytes.subarray(9, 137),
      counter: bytes.readBigUInt64BE(137),
      epochAndRecoveryGeneration: bytes.subarray(177, 193),
      keyRef,
    };
  };
  const folder = async () => {
    const path = await receiverWorkspace(root);
    const { dev, ino } = await lstat(path, { bigint: true });
    return { path, dev, ino };
  };
  const cursor = async (role) => {
    const directory = join(root, role, "sync-integration-v2");
    const names = (await readdir(directory)).filter((name) =>
      /^[\da-f-]{36}$/u.test(name),
    );
    assert.equal(names.length, 1, `Expected one ${role} integration cursor`);
    if (role === "receiver") assert.equal(names[0], original.binding);
    const bytes = await readFile(join(directory, names[0]));
    const state = JSON.parse(bytes.subarray(32));
    assert.ok(
      state.integrated?.head && Number.isSafeInteger(state.integrated_at),
    );
    return state;
  };
  const preference = join(root, "receiver", "sync-pilot-v1.json");
  const unreadablePreference = '{"enabled":true}\n';
  const replacePreference = async (before, after) => {
    assert.ok((await lstat(preference)).isFile());
    assert.equal(await readFile(preference, "utf8"), before);
    const stage = `${preference}.smoke-close`;
    await writeFile(stage, after, { flag: "wx", mode: 0o600 });
    await rename(stage, preference);
  };
  let original;
  let beforeWaitedClose;
  let beforeUnreadableClose;
  return {
    async observeWaitClose(stage, value) {
      const closed = stage === "waitCloseDone" || stage === "unreadableClosed";
      assert.equal(
        await receiverWorkspace(root, !closed),
        original.installed.path,
      );
      const current = await cursor("receiver");
      if (stage === "unreadableSync") {
        beforeUnreadableClose = current;
        await replacePreference("true\n", unreadablePreference);
        return;
      }
      if (stage === "unreadableClosed") {
        assert.equal(
          current.integrated_at,
          beforeUnreadableClose.integrated_at,
        );
        assert.deepEqual(current.integrated, beforeUnreadableClose.integrated);
        await expectText(original.installed.path, waitClosePath, waitCloseNote);
        await replacePreference(unreadablePreference, "true\n");
        return;
      }
      if (stage === "waitCloseOffline") {
        assert.equal(current.integrated_at, Number(value));
        beforeWaitedClose = current;
        return;
      }
      await expectText(original.installed.path, waitClosePath, waitCloseNote);
      if (closed) {
        assert.ok(current.integrated_at > beforeWaitedClose.integrated_at);
        assert.notDeepEqual(
          current.integrated.head,
          beforeWaitedClose.integrated.head,
        );
        await assert.rejects(
          lstat(
            join(
              root,
              "receiver",
              "sync-mutation-journal",
              `${original.binding}.pending`,
            ),
          ),
          { code: "ENOENT" },
        );
      } else {
        assert.equal(current.integrated_at, beforeWaitedClose.integrated_at);
        assert.deepEqual(current.integrated, beforeWaitedClose.integrated);
        await assert.rejects(lstat(join(source, waitClosePath)), {
          code: "ENOENT",
        });
      }
    },
    async observe(stage, binding, copy) {
      const installed = await folder();
      const receiver = await pin("receiver", copy, binding);
      if (stage === "stopped") {
        original = {
          installed,
          destinations: await destinations(),
          binding,
          copy,
          receiver,
          publisher: await pin("publisher", copy),
        };
        await expectText(installed.path, "continued.md", afterResolution);
        await assert.rejects(lstat(join(source, "pruning.md")), {
          code: "ENOENT",
        });
      } else {
        assert.deepEqual(installed, original.installed);
        assert.ok(
          receiver.bytes.equals(original.receiver.bytes),
          "The stopped checkpoint changed",
        );
        const publisher = await pin("publisher", copy);
        assert.equal(
          publisher.counter,
          original.publisher.counter + 1n,
          "Only the publisher should advance the log while the receiver is stopped",
        );
        await expectText(installed.path, "continued.md", stoppedEdit);
        await expectText(source, "pruning.md", afterStop);
      }
      await expectText(source, "continued.md", afterResolution);
      await assert.rejects(lstat(join(installed.path, "pruning.md")), {
        code: "ENOENT",
      });
      await assert.rejects(lstat(join(source, "Gate recovery.md")), {
        code: "ENOENT",
      });
    },
    async verify() {
      assert.deepEqual(await folder(), original.installed);
      assert.deepEqual(await destinations(), original.destinations);
      const { copy, binding } = original;
      for (const role of ["publisher", "receiver"]) {
        const current = await pin(
          role,
          copy,
          role === "receiver" ? binding : undefined,
        );
        for (const field of [
          "scopeAndGenesis",
          "epochAndRecoveryGeneration",
          "keyRef",
        ]) {
          assert.ok(
            current[field].equals(original[role][field]),
            `The ${role} pin changed: ${field}`,
          );
        }
      }
      for (const workspace of [source, original.installed.path]) {
        await expectText(workspace, "continued.md", stoppedEdit);
        await expectText(workspace, "pruning.md", afterStop);
        await expectText(workspace, waitClosePath, waitCloseNote);
      }
      assert.deepEqual(
        (await cursor("publisher")).integrated,
        (await cursor("receiver")).integrated,
      );
    },
  };
}

async function verifyInterruptedReceive(root, { binding, time }) {
  const installed = await receiverWorkspace(root);
  const marker = join(installed, ".situate");
  const history = await readFile(
    join(marker, "conversations/garden-00/history.jsonl"),
    "utf8",
  );
  assert.match(history, /Repair the latch tomorrow\./u);
  assert.match(history, /Water the seedlings on Friday\./u);
  assert.match(history, /There are two seedlings\./u);
  const settings = JSON.parse(
    await readFile(join(marker, "appearance.json"), "utf8"),
  );
  assert.equal(settings.accent, "lemon");
  const localization = JSON.parse(
    await readFile(join(marker, "localization.json"), "utf8"),
  );
  assert.notEqual(localization.formats.date, "dmy-slash");
  await assert.rejects(lstat(join(marker, "keyboard-shortcuts.json")), {
    code: "ENOENT",
  });
  await assert.rejects(lstat(join(marker, "detached-drafts")), {
    code: "ENOENT",
  });
  assert.deepEqual(
    await readFile(join(installed, "gate.md")),
    Buffer.from(mergedGate),
  );

  const record = await readFile(
    join(root, "receiver", "sync-integration-v2", binding),
  );
  // The checksum covers the remaining JSON, which the app checks again on restart.
  const cursor = JSON.parse(record.subarray(32));
  assert.equal(cursor.integrated_at, time);
  assert.equal(cursor.resolution.kind, "conversationAddition");
  assert.ok(cursor.resolution.partial_base);
  assert.notDeepEqual(
    cursor.resolution.predecessor.head,
    cursor.integrated.head,
  );
}

export function authorizationObservations(root) {
  const baseline = new Map();
  const snapshot = async (role, binding) => {
    assert.match(binding, /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/u);
    const cursor = JSON.parse(
      (
        await readFile(join(root, role, "sync-integration-v2", binding))
      ).subarray(32),
    );
    assert.ok(
      cursor.integrated?.head &&
        Number.isSafeInteger(cursor.integrated_at) &&
        cursor.integrated_at > 0,
    );
    const workspace =
      role === "publisher"
        ? await realpath(join(root, "publisher", "Garden"))
        : await receiverWorkspace(root);
    const file = await readFile(join(workspace, "gate.md"), "utf8");
    return {
      binding,
      workspace,
      integrated: cursor.integrated,
      time: cursor.integrated_at,
      file,
    };
  };
  return async (stage, role, value) => {
    if (stage === "ownerBase" || stage === "peerBase") {
      const before = await snapshot(role, value);
      assert.equal(before.file, "The garden gate opens at ten.\n");
      baseline.set(role, before);
    } else if (
      [
        "ownerLost",
        "peerLost",
        "ownerRenewed",
        "peerRenewed",
        "peerTried",
        "peerBlocked",
        "ownerWrote",
        "peerResumed",
        "ownerReceived",
      ].includes(stage)
    ) {
      const before = baseline.get(role);
      const after = await snapshot(role, before.binding);
      if (["ownerWrote", "ownerReceived", "peerResumed"].includes(stage)) {
        assert.equal(after.workspace, before.workspace);
        assert.ok(after.time > before.time);
        assert.notDeepEqual(after.integrated, before.integrated);
        assert.equal(
          await readFile(join(after.workspace, "opening-hours.md"), "utf8"),
          "Open for visitors.\n",
        );
        assert.equal(
          after.file,
          stage === "ownerWrote"
            ? before.file
            : "The garden gate needs a new latch.\n",
        );
      } else {
        const file = ["peerTried", "peerBlocked"].includes(stage)
          ? "The garden gate needs a new latch.\n"
          : before.file;
        assert.deepEqual(after, { ...before, file });
      }
    }
  };
}

export async function runSyncPairSmoke(executable, { syncPair, signal }) {
  const { root, owner, hosted, authorization, reconnectOnly, aging } = syncPair;
  const scale = ["calibration", "extreme"].includes(aging) ? aging : undefined;
  if (aging !== undefined) {
    assert.ok(
      authorization &&
        !reconnectOnly &&
        (scale || ["small", "chat", "five-years"].includes(aging)),
    );
  }
  let sync = hosted
    ? await readSyncHandoff(join(root, "hosted.json"), true)
    : validateSyncHandoff(syncPair.sync);
  if (hosted && (authorization || reconnectOnly || aging))
    throw new Error("Hosted synchronization requires the ongoing journey.");
  const paths = syncEndpoints(join(root, ".."), sync);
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
    const reconnect = reconnectObservations(root);
    const artifacts = [
      ".gate.md.swp",
      ".situate/history.git/objects/.DS_Store",
      ".situate/conversations/.DS_Store",
    ];
    const source = join(root, "publisher", "Garden");
    let writeStart;
    const bridge = await pairBridge(
      paths.pair,
      { publisher, receiver },
      {
        authorization: authorization
          ? authorizationObservations(root)
          : undefined,
        reconnectOnly,
        hosted,
        measureChat: aging === "chat",
        scale,
        observeReconnect: reconnectOnly ? reconnect.observe : undefined,
        signOutPending: async () =>
          (await readdir(join(root, "receiver", "sync-account-local-v1"))).some(
            (name) => name.startsWith("device-signout-"),
          ),
        observeWaitClose: reconnectOnly
          ? reconnect.observeWaitClose
          : undefined,
        verifyDenied: async () => {
          assert.ok(
            !(await readdir(root)).some((name) =>
              /^workspace-smoke-[0-9]+$/u.test(name),
            ),
            "A restore destination was created after rejecting the pairing codes",
          );
        },
        verifyOffline: async () => {
          const installed = await receiverWorkspace(root);
          await assert.rejects(lstat(join(installed, "frost.md")), {
            code: "ENOENT",
          });
        },
        verifyOfflineClose: async () => {
          assert.deepEqual(
            await readFile(
              join(await receiverWorkspace(root, false), offlineNotePath),
            ),
            offlineNote,
          );
          await assert.rejects(
            lstat(join(root, "publisher", "Garden", offlineNotePath)),
            { code: "ENOENT" },
          );
        },
        verifyDirectoryAbsent: async () => {
          const installed = await receiverWorkspace(root);
          await assert.rejects(lstat(join(installed, "greenhouse")), {
            code: "ENOENT",
          });
        },
        verifyDirectoryReceived: async () => {
          await verifyNewDirectory(await receiverWorkspace(root));
          for (const path of artifacts) {
            await writeFile(join(source, path), "local only", { flag: "wx" });
          }
          writeStart = performance.now();
        },
        verifyWriteReceived: async () => {
          const installed = await receiverWorkspace(root);
          assert.deepEqual(
            await readFile(join(installed, "gate.md")),
            Buffer.from(oneSidedGate),
          );
          const elapsed = Math.round(performance.now() - writeStart);
          for (const path of artifacts) {
            assert.equal(
              await readFile(join(source, path), "utf8"),
              "local only",
            );
            await assert.rejects(lstat(join(installed, path)), {
              code: "ENOENT",
            });
          }
          console.log(
            `Existing file edit through verified peer read: ${elapsed} ms`,
          );
        },
      },
    );
    resources.push(bridge);
    await Promise.all(
      [publisher, receiver].map(({ port }) => checkTls(port, sync.ca)),
    );
    if (hosted) {
      const response = await fetch(`http://127.0.0.1:${mail.port}/email`, {
        method: "POST",
        headers: { Authorization: `Bearer ${sync.hostedToken}` },
        redirect: "error",
        signal: AbortSignal.timeout(5000),
      });
      if (!response.ok) throw new Error("Missing hosted test inbox.");
      sync = { ...sync, email: await response.text() };
    }
    const profiles = await Promise.all([
      createSyncProfile({ root, owner }, "publisher", publisher, mail, sync),
      createSyncProfile({ root, owner }, "receiver", receiver, mail, sync),
    ]);
    if (bridge.loopback) {
      for (const profile of profiles)
        await writeFile(join(profile, "pair-bridge"), bridge.loopback, {
          flag: "wx",
          mode: 0o600,
        });
    }
    let sample;
    if (aging) {
      let edits = aging === "five-years" ? fiveYearEdits : 0;
      const start = performance.now();
      if (scale)
        ({ sample, edits } = await seedScale(profiles[0], scale, lifetime));
      else ({ sample } = await seedHistory(profiles[0], edits, lifetime));
      console.log(
        "SITUATE_SMOKE_PROGRESS " +
          JSON.stringify({
            stage: "aging-history",
            details: {
              profile: aging,
              edits,
              ms: Math.round(performance.now() - start),
            },
          }),
      );
    }
    const launch = (role, directory, expectedBlockingStage) =>
      runSmokePhase(executable, {
        args: [`--sync-workspace-smoke=${role}`],
        env: {
          SITUATE_SMOKE_ROOT: directory,
          SITUATE_SMOKE_AGING: aging ? `${aging}:${sample}` : "",
          SITUATE_SMOKE_SEED_PAIRED_PLUGIN:
            role === "publisher" && !authorization ? "1" : "",
          TMPDIR: join(directory, "scratch"),
        },
        phase: `synchronization ${role}`,
        timeout: aging || hosted ? 1500000 : 390000,
        signal: lifetime,
        expectedBlockingStage,
      });
    const receive = async () => {
      if (authorization || reconnectOnly || hosted)
        return launch("receiver", profiles[1]);
      await launch(
        "receiver",
        profiles[1],
        "sync-receive-first-owner-installed",
      );
      await verifyInterruptedReceive(root, bridge.interruptedReceive());
      console.log(
        "The interrupted receive retained its original integration checkpoint.",
      );
      await bridge.advanceInterruptedReceive(lifetime);
      await launch("receiver-resume", profiles[1]);
    };
    const owned = [launch("publisher", profiles[0]), receive()];
    try {
      await Promise.all(owned);
    } finally {
      controller.abort();
      await Promise.allSettled(owned);
    }
    if (authorization) {
      bridge.verifyAuthorizationComplete();
      return;
    }
    const restoredFile = "after-restore.md";
    const expected = "Seeds.\n";
    for (const workspace of [source, await receiverWorkspace(root)]) {
      assert.equal(
        await readFile(join(workspace, restoredFile), "utf8"),
        expected,
      );
    }
    if (hosted) {
      for (const workspace of [source, await receiverWorkspace(root)]) {
        assert.equal(
          await readFile(join(workspace, "continued.md"), "utf8"),
          "A new note after the conflict.\n",
        );
      }
      console.log(
        "Both profiles received the other device's edit after reconnecting.",
      );
      return;
    }
    if (reconnectOnly) {
      await reconnect.verify();
      return;
    }
    const installed = await receiverWorkspace(root);
    await verifyPairResolution(source, installed);
    for (const workspace of [source, installed]) {
      assert.deepEqual(
        await readFile(join(workspace, offlineNotePath)),
        offlineNote,
      );
      assert.deepEqual(
        await readFile(join(workspace, "after-interruption.md")),
        Buffer.from(
          "The publisher added this while the other device was closed.\n",
        ),
      );
    }
    const savedHistory = join(
      ".situate",
      "conversations",
      "garden-00",
      "history.jsonl",
    );
    const publishedHistory = await readFile(join(source, savedHistory), "utf8");
    assert.match(publishedHistory, /There are two seedlings\./u);
    assert.doesNotMatch(publishedHistory, /fixture-provider-only/u);
    const receivedHistory = await readFile(
      join(installed, savedHistory),
      "utf8",
    );
    assert.match(receivedHistory, /There are two seedlings\./u);
    assert.doesNotMatch(receivedHistory, /fixture-provider-only/u);
    const pluginRuntime = ".situate/plugins/garden-review/.runtime";
    for (const file of [
      "schedules.json",
      "schedule-manual-runs/daily-2d61023d-d375-4ecb-99c6-bffd6d20fd50.json",
    ]) {
      assert.deepEqual(
        await readFile(join(installed, pluginRuntime, file)),
        await readFile(join(source, pluginRuntime, file)),
      );
    }
    await assert.rejects(
      lstat(join(installed, pluginRuntime, "runtime-state.json")),
      { code: "ENOENT" },
    );
    const sourceRecovery = join(installed, ".situate/plugin-source-recovery");
    const retainedPackages = await readdir(sourceRecovery);
    assert.equal(retainedPackages.length, 1);
    assert.match(retainedPackages[0], /^garden-review-[0-9a-f-]{36}$/u);
    assert.deepEqual(
      await readFile(
        join(sourceRecovery, retainedPackages[0], "code/SKILL.md"),
      ),
      Buffer.from("Review the garden notes.\n"),
    );
    await assert.rejects(
      lstat(join(source, ".situate/plugin-source-recovery")),
      {
        code: "ENOENT",
      },
    );
    const detached = join(installed, ".situate/detached-drafts");
    const drafts = await readdir(detached);
    assert.equal(drafts.length, 1);
    const draft = await readFile(join(detached, drafts[0]));
    assert.deepEqual(
      draft,
      await readFile(join(source, ".situate/drafts", drafts[0])),
    );
    assert.equal(
      JSON.parse(draft).draft.text,
      "Draft: repair the latch tomorrow.\n",
    );
    assert.deepEqual(
      await readFile(join(installed, "Gate recovery.md")),
      Buffer.from("Draft: repair the latch tomorrow.\n"),
    );
    await assert.rejects(lstat(join(source, "Gate recovery.md")), {
      code: "ENOENT",
    });
    assert.deepEqual(await readdir(join(installed, ".situate/drafts")), []);
    for (const workspace of [source, installed]) {
      assert.equal(
        await readFile(join(workspace, "continued.md"), "utf8"),
        afterResolution,
      );
      await verifyNewDirectory(workspace);
      const frost = await readFile(join(workspace, "frost.md"));
      assert.equal(
        createHash("sha256").update(frost).digest("hex"),
        frostSha256,
      );
    }
    assert.equal(await readFile(join(source, "pruning.md"), "utf8"), afterStop);
    await assert.rejects(lstat(join(installed, "pruning.md")), {
      code: "ENOENT",
    });
    for (const record of [
      "workspace.json",
      "appearance.json",
      "localization.json",
      "keyboard-shortcuts.json",
    ]) {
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
