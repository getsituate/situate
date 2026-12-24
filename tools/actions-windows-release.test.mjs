import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { test } from "node:test";
import { releaseHistoryPlugin } from "../client/scripts/release-history.mjs";
import { canonical, catalogDigest, digest } from "./release-catalog.mjs";

const script = fileURLToPath(
  new URL("./actions-windows-release.mjs", import.meta.url),
);

function actionsEnvironment(temp, source) {
  return {
    ProgramFiles: process.env.ProgramFiles,
    GITHUB_REPOSITORY: "getsituate/situate",
    GITHUB_REF: "refs/heads/main",
    GITHUB_REF_PROTECTED: "true",
    GITHUB_EVENT_NAME: "push",
    GITHUB_WORKFLOW_REF:
      "getsituate/situate/.github/workflows/release-macos.yml@refs/heads/main",
    GITHUB_RUN_ID: "123",
    GITHUB_RUN_ATTEMPT: "2",
    GITHUB_SHA: source,
    GITHUB_OUTPUT: join(temp, "github-output"),
    GITHUB_ENV: join(temp, "github-env"),
    RUNNER_TEMP: temp,
  };
}

function runRelease(mock, stage, env) {
  return spawnSync(
    process.execPath,
    ["--import", pathToFileURL(mock).href, script, stage],
    { env, encoding: "utf8", timeout: 10_000 },
  );
}

test("the Windows build receives the history and migration inputs bound to its reserved version", async (t) => {
  const temp = mkdtempSync(join(tmpdir(), "windows-release-actions-"));
  t.after(() => rmSync(temp, { recursive: true, force: true }));
  const mock = join(temp, "mock-download.mjs");
  writeFileSync(
    mock,
    `import assert from "node:assert/strict";
import childProcess from "node:child_process";
import { copyFileSync } from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import { isAbsolute, join } from "node:path";
import timers from "node:timers/promises";
let calls = 0;
const lookupFailure = process.env.MOCK_LOOKUP_FAILURE;
let now = 0;
Date.now = () => now;
timers.setTimeout = async (ms) => { now += ms; };
childProcess.spawnSync = (command, args) => {
  assert(isAbsolute(command));
  if (args[0] === "api") {
    assert.deepEqual(args, ["api", "repos/getsituate/situate/actions/runs/123/attempts/2/jobs?per_page=100"]);
    if (lookupFailure === "timeout") return { status: null, error: { code: "ETIMEDOUT" } };
    if (lookupFailure === "http")
      return { status: 1, stderr: "gh: server error (HTTP 503): https://example.invalid/?sig=synthetic-secret" };
    if (process.env.MOCK_RECOVERY) {
      const jobs = [{name: "Create GitHub Release", status: "completed", conclusion: "cancelled"}];
      if (calls >= 2) jobs.push({name: "create-runner-check", status: "completed", conclusion: process.env.MOCK_RECOVERY});
      if (calls >= 3) jobs.push({name: "create-retry", status: process.env.MOCK_RETRY ? "completed" : "in_progress", conclusion: process.env.MOCK_RETRY});
      return { status: 0, stdout: JSON.stringify({jobs}) };
    }
    const job = {
      name: "Create GitHub Release",
      status: process.env.MOCK_JOB_FAILED ? "completed" : "in_progress",
      conclusion: process.env.MOCK_JOB_FAILED ? "failure" : null,
    };
    return { status: 0, stdout: JSON.stringify({ jobs: [job] }) };
  }
  assert.deepEqual(args.slice(0, -1), [
    "run", "download", "123", "--repo", "getsituate/situate",
    "--name", "windows-reservation-2", "--dir",
  ]);
  assert(++calls <= 75, "Exceeded the reservation polling budget");
  if (calls <= (process.env.MOCK_RECOVERY ? 3 : lookupFailure ? 2 : 1) || process.env.MOCK_MISSING_ARTIFACT)
    return { status: 1, stderr: "no artifact matches any of the names or patterns provided" };
  for (const name of ["reservation.json", "release-inputs.json", "situate-release-history.json"])
    copyFileSync(join(process.env.MOCK_INPUTS, name), join(args.at(-1), name));
  return { status: 0 };
};
syncBuiltinESMExports();
`,
  );
  const source = "e".repeat(40);
  const env = actionsEnvironment(temp, source);
  const output = env.GITHUB_OUTPUT;
  const environmentFile = env.GITHUB_ENV;
  const reservation = join(temp, "reservation.json");
  const version = "2026.11.23";
  const catalog = {
    schemaVersion: 1,
    installedVersion: version,
    releases: [
      {
        version,
        locales: {
          en: { title: "Changes", entries: [] },
          de: { title: "Änderungen", entries: [] },
        },
      },
    ],
  };
  const catalogBytes = `${canonical(catalog)}\n`;
  const history = join(temp, "situate-release-history.json");
  writeFileSync(history, catalogBytes);
  const manifestBytes = `${canonical({
    schemaVersion: 1,
    kind: "situate-release-inputs",
    source,
    baseline: "d".repeat(40),
    version,
    build: "2026.11.23",
    tag: `v${version}`,
    fragments: [],
    fragmentDigest: digest("[]"),
    migrationMinimumVersions: { 3: "2026.11.10" },
    history: {
      file: "situate-release-history.json",
      sha256: digest(catalogBytes),
      contentSha256: catalogDigest(catalog),
    },
    previous: null,
  })}\n`;
  writeFileSync(join(temp, "release-inputs.json"), manifestBytes);
  const identity = {
    source,
    version,
    operationId: "actions-123-2",
    generatedInputDigest: digest(manifestBytes),
  };
  const run = (overrides) =>
    runRelease(mock, "version", { ...env, MOCK_INPUTS: temp, ...overrides });
  writeFileSync(reservation, JSON.stringify(identity));
  const result = run();
  assert.equal(result.status, 0, result.stderr);
  assert.equal(readFileSync(output, "utf8"), `version=${version}\n`);
  const selected = readFileSync(environmentFile, "utf8");
  const inputs = Object.fromEntries(
    selected
      .trim()
      .split("\n")
      .map((line) => line.split("=")),
  );
  assert.equal(inputs.SITUATE_MIGRATION_MINIMUM_VERSIONS, '{"3":"2026.11.10"}');
  const frontend = await releaseHistoryPlugin({
    version,
    environment: { ...inputs, SITUATE_RELEASE_VERSION: version },
  }).config();
  assert.deepEqual(
    JSON.parse(frontend.define.__SITUATE_RELEASE_HISTORY__),
    catalog,
  );

  for (const [failure, reason] of [
    ["timeout", "ETIMEDOUT"],
    ["http", "HTTP 503"],
  ]) {
    const recovered = run({
      MOCK_LOOKUP_FAILURE: failure,
      GITHUB_ENV: join(temp, `env-${failure}`),
      GITHUB_OUTPUT: join(temp, `output-${failure}`),
    });
    assert.equal(recovered.status, 0, recovered.stderr);
    assert.equal(
      readFileSync(join(temp, `output-${failure}`), "utf8"),
      `version=${version}\n`,
    );
    assert.equal(
      recovered.stderr.trim(),
      `Could not check the producer of windows-reservation-2 (${reason}); still waiting for the artifact.`,
    );
  }
  const missing = run({
    MOCK_LOOKUP_FAILURE: "timeout",
    MOCK_MISSING_ARTIFACT: "1",
  });
  assert.equal(missing.status, 1, missing.stderr);
  assert.match(missing.stderr, /Timed out waiting for windows-reservation-2/u);

  const recovery = {
    MOCK_RECOVERY: "success",
    GITHUB_ENV: join(temp, "env-recovered"),
    GITHUB_OUTPUT: join(temp, "output-recovered"),
  };
  const retry = run(recovery);
  assert.equal(retry.status, 0, retry.stderr);
  assert.equal(
    readFileSync(recovery.GITHUB_OUTPUT, "utf8"),
    `version=${version}\n`,
  );
  assert.match(run({ MOCK_RECOVERY: "failure" }).stderr, /cannot be retried/);
  assert.match(
    run({ ...recovery, MOCK_RETRY: "cancelled" }).stderr,
    /create-retry did not succeed/,
  );
  const failedProducer = run({ MOCK_JOB_FAILED: "1" });
  assert.notEqual(failedProducer.status, 0);
  assert.match(failedProducer.stderr, /Create GitHub Release did not succeed/);
  assert.notEqual(run({ GITHUB_SHA: "f".repeat(40) }).status, 0);
  writeFileSync(
    reservation,
    JSON.stringify({ ...identity, operationId: "actions-123-1" }),
  );
  assert.notEqual(run().status, 0);
  writeFileSync(reservation, JSON.stringify(identity));
  writeFileSync(history, `${catalogBytes} \n`);
  const tampered = run();
  assert.notEqual(tampered.status, 0);
  assert.match(tampered.stderr, /Sealed catalog bytes differ/);
  assert.equal(readFileSync(environmentFile, "utf8"), selected);
  assert.equal(readFileSync(output, "utf8"), `version=${version}\n`);
});

function runnerCheck(t, command) {
  const temp = mkdtempSync(join(tmpdir(), "release-runner-check-"));
  t.after(() => rmSync(temp, { recursive: true, force: true }));
  const mock = join(temp, "mock-api.mjs");
  writeFileSync(
    mock,
    `import assert from "node:assert/strict";
import childProcess from "node:child_process";
import { syncBuiltinESMExports } from "node:module";
childProcess.spawnSync = (_, [command, path]) => {
  assert.equal(command, "api");
  if (path === "repos/getsituate/situate/actions/runs/123/attempts/2/jobs?per_page=100")
    return { status: 0, stdout: process.env.JOBS };
  assert.equal(path, "repos/getsituate/situate/check-runs/987/annotations?per_page=100");
  return process.env.ANNOTATIONS ? { status: 0, stdout: process.env.ANNOTATIONS } : { status: 1, stderr: "HTTP 403" };
};
syncBuiltinESMExports();
`,
  );
  const env = actionsEnvironment(temp, "a".repeat(40));
  return (jobs, annotations) =>
    runRelease(mock, command, {
      ...env,
      JOBS: JSON.stringify({ jobs }),
      ANNOTATIONS: annotations ? JSON.stringify(annotations) : "",
    });
}

test("only a confirmed failure to assign the release Mac permits another request", (t) => {
  const check = runnerCheck(t, "check-unassigned-creator");
  const job = {
    id: 987,
    name: "Create GitHub Release",
    head_sha: "a".repeat(40),
    status: "completed",
    conclusion: "cancelled",
    runner_id: 0,
    runner_name: "",
    labels: ["xcode-27"],
    steps: [],
  };
  const unavailable = {
    path: ".github",
    annotation_level: "failure",
    message:
      "The job was not acquired by Runner of type hosted even after multiple attempts",
  };
  const allowed = check([job], [unavailable]);
  assert.equal(allowed.status, 0, allowed.stderr);
  for (const jobs of [
    [],
    [job, job],
    ...[
      { name: "create-retry" },
      { head_sha: "b".repeat(40) },
      { status: "in_progress" },
      { conclusion: "failure" },
      { runner_id: 42 },
      { runner_name: "hosted" },
      { labels: ["macos-latest"] },
      { steps: [{ name: "Set up job" }] },
      { steps: undefined },
    ].map((override) => [{ ...job, ...override }]),
  ])
    assert.equal(check(jobs, [unavailable]).status, 1);
  for (const annotations of [
    null,
    [],
    [unavailable, unavailable],
    [{ ...unavailable, path: "build.sh" }],
    [{ ...unavailable, message: "The operation was canceled." }],
  ])
    assert.equal(check([job], annotations).status, 1);
});

test("only a confirmed runner disconnect during unfinished ARM64 tests permits a new attempt", (t) => {
  const run = runnerCheck(t, "check-runner-loss");
  const lost = {
    path: ".github",
    annotation_level: "failure",
    message:
      "The hosted runner lost communication with the server. Additional details.",
  };
  const running = {
    name: "Run ./tools/test-windows-arm64.ps1",
    status: "in_progress",
    conclusion: null,
  };
  const job = {
    id: 987,
    name: "Qualify Windows on native ARM64",
    head_sha: "a".repeat(40),
    status: "completed",
    conclusion: "failure",
    steps: [running],
  };
  const check = (jobs, annotations = [lost]) => run(jobs, annotations);
  const allowed = check([job]);
  assert.equal(allowed.status, 0, allowed.stderr);
  for (const jobs of [
    [],
    [job, job],
    [{ ...job, head_sha: "b".repeat(40) }],
    [{ ...job, conclusion: "cancelled" }],
    [
      {
        ...job,
        steps: [{ ...running, status: "completed", conclusion: "failure" }],
      },
    ],
    [
      {
        ...job,
        steps: [
          { ...running, name: "Run ./tools/test-windows-release-arm64.ps1" },
        ],
      },
    ],
  ])
    assert.equal(check(jobs).status, 1);
  assert.match(check([job], null).stderr, /Cannot verify runner loss/);
  for (const annotations of [
    [],
    [{ ...lost, message: "Timeout" }],
    [lost, lost],
  ])
    assert.match(check([job], annotations).stderr, /did not confirm/);
});

test("collect waits for ARM64 recovery and retries downloads without reusing partial files", (t) => {
  const temp = mkdtempSync(join(tmpdir(), "windows-release-collect-"));
  t.after(() => rmSync(temp, { recursive: true, force: true }));
  const mock = join(temp, "mock-collect.mjs");
  writeFileSync(
    mock,
    `import assert from "node:assert/strict";
import childProcess from "node:child_process";
import { existsSync, readdirSync, writeFileSync } from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import { join } from "node:path";
import timers from "node:timers/promises";
let calls = 0;
let previousPath;
timers.setTimeout = async () => {};
let receipts = 0;
childProcess.spawnSync = (_, args) => {
  if (args[0] === "api") {
    assert(receipts <= 2);
    const jobs = [{name: "Qualify Windows on native ARM64", status: "completed", conclusion: "failure"}];
    if (receipts === 2) jobs.push(
      {name: "windows-runner-loss", status: "completed", conclusion: process.env.MOCK_GATE ?? "success"},
      {name: "windows-qualification-retry", status: process.env.MOCK_RETRY ? "completed" : "in_progress", conclusion: process.env.MOCK_RETRY},
    );
    return {status: 0, stdout: JSON.stringify({jobs})};
  }
  const name = args[6];
  if (name === "windows-qualification-2" && ++receipts <= 2)
    return {status: 1, stderr: "no artifact matches any of the names or patterns provided"};
  const path = args.at(-1);
  assert.deepEqual(args.slice(0, -1), [
    "run", "download", "123", "--repo", "getsituate/situate", "--name", name, "--dir",
  ]);
  assert.deepEqual(readdirSync(path), []);
  if (name === "windows-arm64-2") {
    if (previousPath) assert(!existsSync(previousPath));
    previousPath = path;
    assert(++calls <= 3);
    if (calls === 1 || process.env.MOCK_PERSISTENT_FAILURE) {
      writeFileSync(join(path, "incomplete"), "partial artifact");
      return { status: 1, stderr: "error downloading windows-arm64-2: HTTP 404 (https://example.invalid/?sig=synthetic-secret)" };
    }
    if (calls === 2) return { status: null, error: { code: "ETIMEDOUT" } };
  } else {
    assert(["windows-x64-2", "windows-qualification-2"].includes(name));
  }
  writeFileSync(join(path, name === "windows-qualification-2" ? "qualification.json" : "installer"), name);
  return { status: 0 };
};
syncBuiltinESMExports();
`,
  );
  const env = actionsEnvironment(temp, "e".repeat(40));
  const result = runRelease(mock, "collect", env);
  assert.equal(result.status, 0, result.stderr);
  const inputs = Object.fromEntries(
    readFileSync(env.GITHUB_ENV, "utf8")
      .trim()
      .split("\n")
      .map((line) => line.split("=")),
  );
  assert.equal(
    readFileSync(join(inputs.SITUATE_WINDOWS_X64, "installer"), "utf8"),
    "windows-x64-2",
  );
  assert.equal(
    readFileSync(join(inputs.SITUATE_WINDOWS_ARM64, "installer"), "utf8"),
    "windows-arm64-2",
  );
  assert.equal(
    readFileSync(inputs.SITUATE_WINDOWS_QUALIFICATION_FILE, "utf8"),
    "windows-qualification-2",
  );

  for (const [failure, reason] of [
    [{ MOCK_GATE: "failure" }, /cannot be retried/],
    [{ MOCK_RETRY: "failure" }, /windows-qualification-retry did not succeed/],
  ]) {
    const blockedEnv = join(temp, "blocked-env");
    const blocked = runRelease(mock, "collect", {
      ...env,
      ...failure,
      GITHUB_ENV: blockedEnv,
    });
    assert.equal(blocked.status, 1);
    assert.match(blocked.stderr, reason);
    assert.throws(() => readFileSync(blockedEnv), { code: "ENOENT" });
  }

  const failedEnv = join(temp, "failed-env");
  const failed = runRelease(mock, "collect", {
    ...env,
    GITHUB_ENV: failedEnv,
    MOCK_PERSISTENT_FAILURE: "1",
  });
  assert.equal(failed.status, 1, failed.stderr);
  assert.match(
    failed.stderr,
    /Could not download windows-arm64-2 \(HTTP 404\)/u,
  );
  assert.doesNotMatch(failed.stderr, /synthetic-secret/u);
  assert.throws(() => readFileSync(failedEnv), { code: "ENOENT" });
});
