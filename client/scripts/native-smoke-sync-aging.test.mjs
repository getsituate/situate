import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { runInNewContext } from "node:vm";
import { parseSmokeOptions } from "./native-smoke-runtime.mjs";
import { measurements } from "./native-smoke-sync-aging-report.mjs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import {
  fiveYearEdits,
  seedHistory,
  seedScale,
  scaleResults,
  scaleFields,
} from "./native-smoke-sync-aging.mjs";

test("aging selects only the paired authorization journey and retains smoke isolation", () => {
  for (const profile of [
    "small",
    "chat",
    "five-years",
    "calibration",
    "extreme",
  ]) {
    const flag = `--sync-workspace-aging-${profile}`;
    const options = parseSmokeOptions([flag]);
    assert.equal(options.syncAging, profile);
    assert.equal(options.syncAuthorization, true);
    assert.equal(options.syncWorkspaceOnly, true);
    assert.equal(options.release, false);
    assert.throws(() => parseSmokeOptions([flag, "--release"]));
  }
  assert.equal(
    parseSmokeOptions(["--sync-workspace-authorization"]).syncAging,
    undefined,
  );
  assert.throws(() => parseSmokeOptions(["--sync-workspace-aging-1"]));
});

test("load profiles check guest capacity before creating a pack", async (t) => {
  const root = await mkdtemp(join(tmpdir(), "load-preflight-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const low = async () => ({ bavail: 255, bsize: 1024 ** 3 });
  await assert.rejects(seedScale(root, "extreme", undefined, low), /256 GiB/);
  const { repo, sample, edits } = await seedScale(
    root,
    "calibration",
    undefined,
    low,
  );
  assert.equal(edits, 399);
  const git = (...args) =>
    execFileSync("git", ["--git-dir", repo, ...args], {
      cwd: root,
      env: { PATH: process.env.PATH, HOME: root, GIT_CONFIG_NOSYSTEM: "1" },
      encoding: "utf8",
    });
  git("fsck", "--strict", "--full", "--no-progress");
  assert.equal(git("rev-list", "--count", "HEAD").trim(), "400");
  assert.equal(git("show", sample + ":Daily.md"), "Garden log 199\n");
  assert.equal(
    Number(git("show", "-s", "--format=%ct", "HEAD")),
    1609459200 + 5 * 365 * 86400,
  );
});

test("load results require 20 complete rounds and gate the unrounded nearest rank", () => {
  const messages = new Map([["ownerReceived", "1"]]);
  const fields = scaleFields();
  const publish = (name, role, value) => {
    const [writer, pattern, prior] = fields[name];
    assert.equal(writer, role);
    assert.ok(messages.has(prior));
    assert.match(value, pattern);
    messages.set(name, value);
  };
  const keys = "ABCDEFGHIJKLMNOPQRST";
  for (const key of keys) {
    publish("editReady" + key, "receiver", "1");
    publish("editSeen" + key, "publisher", "1");
    publish(
      "sent" + key,
      "receiver",
      "1700000000000000:49999:100000:200000:100000:200000",
    );
    publish("seen" + key, "publisher", key === "T" ? "6000000" : "4999999");
  }
  for (const key of keys) {
    publish("open" + key, "receiver", "1");
    publish("ready" + key, "receiver", "1700000000000000");
    publish("warm" + key, "receiver", "2000000");
  }
  const metrics = scaleResults(messages);
  assert.deepEqual(metrics.peerRead, {
    count: 20,
    p95: 4999.999,
    max: 6000,
    limit: 5000,
    pass: true,
  });
  assert.equal(metrics.inputFrame.pass, true);
  for (const key of ["list", "open", "create", "capture", "reopen"])
    assert.equal(metrics[key].pass, false);
  messages.set("seenS", "5000000");
  assert.equal(scaleResults(messages).peerRead.pass, false);
  messages.delete("warmM");
  assert.throws(() => scaleResults(messages), /Invalid load sample/);
  messages.delete("sentB");
  assert.throws(() => scaleResults(messages), /Missing load round/);
});

test("load windows exchange distinct drafts and time each fresh workspace window", async () => {
  const script = await readFile(
    new URL(
      "../app/src-tauri/tests/support/sync-smoke-scale.js",
      import.meta.url,
    ),
    "utf8",
  );
  const messages = new Map([["ownerReceived", "1"]]);
  const pending = new Map();
  const fields = scaleFields();
  const channel = {
    async publish(key, value = "1") {
      const [, pattern, previous] = fields[key];
      assert.ok(messages.has(previous));
      assert.ok(!messages.has(key));
      assert.match(value, pattern);
      messages.set(key, value);
      pending.get(key)?.resolve(value);
    },
    async take(key) {
      if (!pending.has(key)) pending.set(key, Promise.withResolvers());
      return messages.get(key) ?? pending.get(key).promise;
    },
  };
  const chats = new Map();
  const snapshots = new Set();
  const field = {
    value: "# Garden\n",
    focus() {},
    dispatchEvent() {},
    getClientRects: () => [{}],
    setRangeText(c) {
      this.value += c;
    },
  };
  const document = {
    activeElement: field,
    visibilityState: "visible",
    querySelector: (selector) =>
      selector.startsWith("textarea")
        ? field
        : { click() {}, getBoundingClientRect: () => ({ width: 0 }) },
    querySelectorAll: (selector) =>
      selector === "dialog[open] button"
        ? [{ textContent: "Close now", click: () => confirmedCloses++ }]
        : [field],
  };
  let time = 0,
    closes = 0,
    confirmedCloses = 0;
  const windows = [];
  const profile = { chats: 50000 };
  const readText = async () => field.value;
  const quiet = async () => ({ lastIntegratedAt: 1 });
  const sync = async () => ({ checkId: 1 });
  const invoke = async (command, args) => {
    time += 2;
    switch (command) {
      case "smoke_window_state":
        return;
      case "ai_conversations":
        assert.equal(args.archived, false);
        return [{ id: "garden-00" }];
      case "ai_conversation_snapshot":
        snapshots.add(args.conversation);
        return {
          record: {
            id: args.conversation,
            messages: [{ content: `Observation ${args.conversation}/19` }],
          },
        };
      case "ai_create_conversation": {
        assert.match(args.id, /^[a-z0-9-]+$/u);
        const chat = { id: args.id, draft: args.initial.draft };
        chats.set(args.id, chat);
        return chat;
      }
      case "ai_conversation_read":
        return chats.get(args.conversation);
      case "workspace_snapshot":
        return {
          ready: true,
          open: [],
          known: [{ id: "scope", name: "Paired garden" }],
        };
      case "workspace_action":
        if (args.action === "close") {
          closes++;
          return closes !== 2;
        }
        assert.equal(args.action, "open");
        windows.push(
          profile.ready(
            channel,
            String.fromCharCode(65 + windows.length),
            "scope",
            readText,
            sync,
            quiet,
          ),
        );
        return true;
      default:
        assert.fail(command);
    }
  };
  runInNewContext(script, {
    window: {
      syncSmokeAging: profile,
      nativeSmokeWait: { invoke, wait: async (probe) => probe() },
    },
    document,
    Event,
    performance: { now: () => time++, timeOrigin: 1700000000000 },
    requestAnimationFrame: (cb) => cb(),
  });
  const mark = async () => {};
  const args = {
    scope: "scope",
    sync,
    quiet,
    readText,
    channel,
    mark,
    click: async () => {},
    fixture: async (action, key) => {
      assert.equal(action, "timeCapture");
      return key === "arm" ? "" : "22000";
    },
  };
  await Promise.all([
    profile.measureScale({ ...args, owner: true }),
    profile.measureScale({ ...args, owner: false }),
    profile.reopen(channel, mark),
  ]);
  const completed = await Promise.all(windows);
  assert.equal(completed.filter(Boolean).length, 1);
  assert.equal(closes, 20);
  assert.equal(confirmedCloses, 1);
  assert.equal(snapshots.size, 20);
  assert.ok(snapshots.has("archive-49999"));
  assert.equal(chats.size, 20);
  assert.equal(scaleResults(messages).capture.p95, 22);
});

test("the editor probe waits for each saved burst, completed poll and exact historical sample", async () => {
  const script = await readFile(
    new URL(
      "../app/src-tauri/tests/support/sync-smoke-aging.js",
      import.meta.url,
    ),
    "utf8",
  );
  const profile = { name: "five-years", sample: "a".repeat(40) };
  const events = [];
  let time = 0,
    timer,
    frame,
    inputs = 0,
    checks = 0,
    reads = 0;
  const field = {
    value: "# Garden\n",
    dispatchEvent() {
      inputs++;
    },
  };
  const document = {
    visibilityState: "visible",
    querySelector(selector) {
      if (selector.startsWith("button.file-entry")) return { click() {} };
      if (selector.startsWith("textarea")) return field;
    },
  };
  const window = {
    syncSmokeAging: profile,
    nativeSmokeWait: {
      wait: async (probe) => {
        const result = await probe();
        assert.ok(result);
        return result;
      },
      invoke: async (command, args) => {
        if (command === "smoke_window_state") return;
        assert.equal(command, "files_request");
        assert.equal(args.request.revision, profile.sample);
        assert.equal(args.request.exactPath, true);
        return {
          status: "ok",
          document: { version: { text: "Garden log 91250\n" } },
        };
      },
    },
  };
  runInNewContext(script, {
    window,
    document,
    Event,
    performance: { now: () => time++ },
    setInterval(callback) {
      timer = callback;
    },
    clearInterval() {
      timer = undefined;
    },
    requestAnimationFrame(callback) {
      frame = callback;
    },
    cancelAnimationFrame() {
      frame = undefined;
    },
    setTimeout(done, delay) {
      time += delay;
      timer();
      frame();
      done();
    },
  });
  await profile.verify(
    "scope",
    () => "Garden log 059/20: sample 000, temperature 10",
  );
  await profile.measure({
    scope: "scope",
    click: async () => {},
    sync: async () => ({ checkId: ++checks }),
    quiet: async (_, predicate) => {
      const status = {
        bindingId: "same",
        checkId: checks,
        lastIntegratedAt: reads ? 2 : 1,
      };
      if (predicate) assert.ok(predicate(status));
      return status;
    },
    readText: () => {
      assert.equal(inputs, ++reads * 12);
      return field.value;
    },
    mark: (stage) => events.push({ stage: `sync-${stage}` }),
  });
  assert.deepEqual(
    [checks, reads, inputs, timer, frame],
    [3, 6, 72, undefined, undefined],
  );
  assert.equal(field.value, "# Garden\n" + "spring days\n".repeat(6));
  const lines = [
    ...events,
    {
      stage: "aging-history",
      details: { profile: "five-years", edits: 182500 },
    },
    { stage: "aging-open-start", elapsedMs: 500 },
    { stage: "sync-aging-ready-publisher", elapsedMs: 615 },
    { stage: "sync-download", elapsedMs: 75 },
    {
      stage: "sync-download-result",
      elapsedMs: 150,
      details: { outcome: "opened" },
    },
    { stage: "sync-aging-first-sync-198" },
    { stage: "sync-aging-catchup-90" },
    { stage: "sync-aging-roundtrip-240" },
    { stage: "sync-aging-restored-history" },
  ].map((event) => `SITUATE_SMOKE_PROGRESS ${JSON.stringify(event)}`);
  lines.push(
    'SITUATE_NATIVE_SMOKE {"passed":true}',
    'SITUATE_NATIVE_SMOKE {"passed":true}',
  );
  assert.throws(() => measurements(lines.join("\n"), "five-years"));
  lines.push(
    "Disposable PostgreSQL state verified: --sync-workspace-aging-five-years",
  );
  const rows = measurements(lines.join("\n"), "five-years");
  assert.equal(rows["Publisher open to ready"], 115);
  assert.equal(rows["Download to opened"], 75);
  assert.equal(rows["First upload to confirmed publication"], 198);
  assert.throws(() => measurements(lines.join("\n"), "small"));
});

test("chat timings use automatic exchange and verified peer reads after both warm-ups", async () => {
  const script = await readFile(
    new URL(
      "../app/src-tauri/tests/support/sync-smoke-aging.js",
      import.meta.url,
    ),
    "utf8",
  );
  const profile = { name: "chat" };
  const content =
    "Observation journal-059-1/39: " +
    "Review the garden notes for this week. ".repeat(320);
  const window = {
    syncSmokeAging: profile,
    nativeSmokeWait: {
      invoke: async (command, args) => {
        assert.equal(command, "ai_conversation_history");
        assert.equal(args.conversation, "journal-059-1");
        return {
          metadata: { selectedEntryId: "m39" },
          entries: [{ data: { message: { content } } }],
        };
      },
    },
  };
  let time = 1609459200000;
  runInNewContext(script, { window, Date: { now: () => time } });
  const gates = new Map(
    ["chatReady", "chatSent", "chatRead", "turnSent", "turnRead"].map((key) => [
      key,
      Promise.withResolvers(),
    ]),
  );
  const events = [];
  let warmed = 0;
  await Promise.all(
    [true, false].map((owner) => {
      let checkId = 0;
      let integrated = 0;
      return profile.measureChat({
        owner,
        channel: {
          publish: (key, value) => gates.get(key).resolve(value),
          take: (key) => gates.get(key).promise,
        },
        sync: (action) => {
          assert.equal(action, "syncNow");
          assert.equal(checkId, 0);
          return { checkId: ++checkId };
        },
        quiet: (_, accepts) => {
          if (integrated)
            assert.equal(
              accepts({ checkId, lastIntegratedAt: integrated }),
              false,
            );
          time += 10;
          const status = { checkId, lastIntegratedAt: ++integrated };
          assert.ok(accepts(status));
          if (integrated === 1) warmed++;
          return status;
        },
        fixture: (action) => {
          assert.equal(warmed, 2);
          assert.equal(owner, false);
          events.push(action);
          time += 5;
        },
        verifyChat: () => {
          assert.equal(owner, true);
          time += 3;
        },
        verifyTurn: () => {
          assert.equal(owner, true);
          time += 7;
        },
        mark: (stage) => events.push(stage),
      });
    }),
  );
  assert.deepEqual(events, [
    "saveFirstMixedChat",
    "aging-chat-peer-read-ms-28",
    "continueMixedChat",
    "aging-turn-peer-read-ms-32",
  ]);
});

async function checkFixture(t, edits) {
  const root = await mkdtemp(join(tmpdir(), "situate-aging-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const start = performance.now();
  const { repo, sample } = await seedHistory(root, edits);
  t.diagnostic(
    `Generated ${edits} edits in ${Math.round(performance.now() - start)} ms`,
  );
  const git = (...args) =>
    execFileSync("git", ["--git-dir", repo, ...args], {
      cwd: root,
      env: { PATH: process.env.PATH, HOME: root, GIT_CONFIG_NOSYSTEM: "1" },
      encoding: "utf8",
    });
  git("fsck", "--strict", "--full", "--no-progress");
  assert.equal(Number(git("rev-list", "--count", "HEAD")), edits + 1);
  assert.equal(git("show", "HEAD:Daily.md"), "# Garden\n");
  assert.equal(git("rev-parse", `HEAD~${Math.ceil(edits / 2)}`).trim(), sample);
  for (const i of new Set([0, Math.floor(edits / 2), edits])) {
    const revision = `HEAD~${edits - i}`;
    const [stamp, tree, , , message] = git(
      "show",
      "-s",
      "--format=%ct%n%T%n%B",
      revision,
    ).split("\n");
    assert.equal(Number(stamp), 1609459200 + i * 864);
    assert.deepEqual(JSON.parse(message.split("Situate-History: ")[1]), {
      version: 1,
      parent_tree: i ? git("rev-parse", `${revision}^^{tree}`).trim() : null,
      result_tree: tree,
      fact: { kind: i ? "observation" : "change" },
    });
    if (i !== edits)
      assert.equal(git("show", `${revision}:Daily.md`), `Garden log ${i}\n`);
  }
  await assert.rejects(seedHistory(root, edits), { code: "EEXIST" });
  await assert.rejects(
    seedHistory(root, fiveYearEdits + 1),
    /Invalid edit count/,
  );
}

test("small history starts with the same editable note", (t) =>
  checkFixture(t, 0));
test("the Git chain crosses pack boundaries without losing an edit", (t) =>
  checkFixture(t, 7301));
test(
  "five years contain 182,500 individual verifiable observations",
  {
    skip: process.env.SITUATE_VERIFY_AGING_FIXTURE !== "1",
  },
  (t) => checkFixture(t, 182500),
);
