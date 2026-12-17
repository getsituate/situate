import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { runInNewContext } from "node:vm";
import { parseSmokeOptions } from "./native-smoke-runtime.mjs";
import { measurements } from "./native-smoke-sync-aging-report.mjs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fiveYearEdits, seedHistory } from "./native-smoke-sync-aging.mjs";

test("aging selects only the paired authorization journey and retains smoke isolation", () => {
  for (const profile of ["small", "five-years"]) {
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
