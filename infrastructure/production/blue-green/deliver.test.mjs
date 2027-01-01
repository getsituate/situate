import test from "node:test";
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { deliver, promoteLocked, selection } from "./deliver.mjs";
import { deploymentGate, hostingReadiness } from "../hosting-deployment.mjs";
import { blueGreenDigest } from "../hosting-inputs.mjs";

const sha = "a".repeat(40);
const previous = "b".repeat(40);
const image = "ghcr.io/getsituate/situate-backend@sha256:" + "c".repeat(64);
const binding = "d".repeat(64);
const env = {
  GITHUB_ACTIONS: "true",
  GITHUB_REPOSITORY: "getsituate/situate",
  GITHUB_REF: "refs/heads/main",
  GITHUB_REF_PROTECTED: "true",
  GITHUB_WORKFLOW_REF:
    "getsituate/situate/.github/workflows/deploy-backend.yml@refs/heads/main",
  GITHUB_WORKFLOW_SHA: sha,
  GITHUB_SHA: sha,
  GITHUB_SERVER_URL: "https://github.com",
  GITHUB_RUN_ATTEMPT: "1",
  GITHUB_EVENT_NAME: "push",
  BACKEND_ACTION: "rollout",
  SELECTED_BASE: previous,
  REPLACE_APP: "true",
  SELECTED_BINDING: binding,
};

function runner(options = {}) {
  const calls = [];
  const outputs = [];
  return {
    calls,
    outputs,
    git: (args) => (args[0] === "diff" ? "" : sha),
    gate: {
      check: async () => ({ ready: false, previous }),
      begin: async () => calls.push("begin"),
      succeed: async () => calls.push("success"),
    },
    digest: (revision) => revision,
    output: (value) => outputs.push(value),
    execute: (action, input, begin) => {
      if (begin)
        return begin().then(() => calls.push([action, input.RELOAD_ORIGIN]));
      calls.push([action, input.RELOAD_ORIGIN]);
      return JSON.stringify({ image, binding });
    },
    ...options,
  };
}

test("classifies an origin update without selecting an application replacement", async () => {
  const inspect = runner({ digest: () => "same" });
  await deliver("plan", env, inspect);
  assert.deepEqual(inspect.outputs, [
    "needed=true",
    "replace=false",
    `image=${image}`,
    `binding=${binding}`,
    `base=${previous}`,
  ]);
  await deliver("promote", { ...env, REPLACE_APP: "false" }, inspect);
  assert.deepEqual(inspect.calls, [
    ["plan", undefined],
    "begin",
    ["promote", "true"],
    "success",
  ]);
});

test("protected replacement is fenced and does not reload unchanged origin rules", async () => {
  const replace = runner();
  await deliver("promote", env, replace);
  assert.deepEqual(replace.calls, ["begin", ["promote", "false"], "success"]);
  const failed = runner({
    execute: async (_action, _input, begin) => {
      await begin();
      throw new Error("interrupted");
    },
  });
  await assert.rejects(deliver("promote", env, failed), /interrupted/);
  assert.deepEqual(failed.calls, ["begin"]);
});

test("the origin diff accepts only full commit IDs after Git options", async () => {
  const run = runner();
  const commands = [];
  run.git = (args) => {
    commands.push(args);
    return args[0] === "diff"
      ? "infrastructure/production/docker/nginx.conf"
      : sha;
  };
  await deliver("promote", env, run);
  assert.deepEqual(commands.at(-1), [
    "diff",
    "--name-only",
    "--end-of-options",
    previous + "^{commit}",
    sha + "^{commit}",
    "--",
    "infrastructure/production/docker/nginx.conf",
  ]);
  assert.deepEqual(run.calls, ["begin", ["promote", "true"], "success"]);

  const invalid = "--output=other";
  run.gate.check = async () => ({ ready: false, previous: invalid });
  await assert.rejects(
    deliver("promote", { ...env, SELECTED_BASE: invalid }, run),
    /full hosting source commit/,
  );
  assert.equal(commands.filter(([cmd]) => cmd === "diff").length, 1);
});

test("busy publishers never open an operation; only a confirmed operation can promote", async () => {
  const child = (script) =>
    spawn(process.execPath, ["-e", script], { env: {}, timeout: 5000 });
  let operations = 0;
  const begin = async () => ++operations;
  await assert.rejects(
    promoteLocked(child("process.exit(1)"), begin),
    /publication locks/,
  );
  assert.equal(operations, 0);
  const promote = `
    console.log("locked");
    const command = require("node:fs").readFileSync(0, "utf8");
    if (command === "promote\\n") console.log("complete");
    else process.exit(1);
  `;
  const denied = child(promote);
  await assert.rejects(
    promoteLocked(denied, async () => {
      throw new Error("journal failed");
    }),
    /journal failed/,
  );
  assert.equal(denied.exitCode, 1);
  await promoteLocked(child(promote), begin);
  await assert.rejects(
    promoteLocked(child(promote + "process.exit(1)"), begin),
    /unconfirmed/,
  );
  assert.equal(operations, 2);
});

test("only a manual rollout can requalify a reconciled deployment", async () => {
  const record = { ready: false, recoveryId: 93 };
  const recovery = { ...env, GITHUB_EVENT_NAME: "workflow_dispatch" };
  assert.throws(() => selection(env, record), /manual rollout/);
  assert.throws(() => selection(recovery, { ready: false }), /manual rollout/);
  assert.deepEqual(selection(recovery, record), {
    needed: true,
    replace: true,
    base: "inactive-93",
  });
  const run = runner();
  run.gate.check = async () => record;
  await deliver("plan", recovery, run);
  assert.ok(run.outputs.includes("base=inactive-93"));
  assert.ok(run.outputs.includes("replace=true"));
  await assert.rejects(
    deliver("promote", { ...recovery, SELECTED_BASE: "inactive-92" }, run),
    /selection changed/,
  );
  await deliver("promote", { ...recovery, SELECTED_BASE: "inactive-93" }, run);
  assert.deepEqual(run.calls, [
    ["plan", undefined],
    "begin",
    ["promote", "true"],
    "success",
  ]);
});

test("rejects mismatched selection and unprotected runs before writing", async () => {
  for (const change of [
    { SELECTED_BASE: sha },
    { REPLACE_APP: "false" },
    { GITHUB_REF_PROTECTED: "false" },
    { GITHUB_RUN_ATTEMPT: "2" },
    { BACKEND_ACTION: "invalid" },
  ]) {
    const run = runner();
    await assert.rejects(deliver("promote", { ...env, ...change }, run));
    assert.deepEqual(run.calls, []);
  }
});

test("only a trusted blue-green operation authorizes publication or recovery", async () => {
  const creator = { login: "github-actions[bot]" };
  const environment = "hosting-production-operation";
  const record = {
    id: 1,
    sha,
    environment,
    creator,
    task: "deploy:blue-green",
  };
  const input = {
    token: "synthetic",
    runId: "42",
    revision: sha,
    digest: () => "same",
    fetchImpl: async (url) =>
      Response.json(
        url.pathname.endsWith("/statuses")
          ? [{ state: "success", creator, environment }]
          : [record],
      ),
  };
  assert.equal((await hostingReadiness(input)).ready, true);
  record.task = "unrelated";
  await assert.rejects(hostingReadiness(input), /no trusted success/);
  await assert.rejects(deploymentGate(input).check(), /No trusted/);
});

test("slot digest distinguishes app changes from origin rules and tests", () => {
  const tree = (name, version) => (_, args) => {
    const includes = args.some((p) => name === p || name.startsWith(p + "/"));
    const compose = "infrastructure/production/blue-green/app/compose.yaml";
    return (
      "100644 blob app\t" +
      compose +
      (includes ? "\n100644 blob " + version + "\t" + name : "")
    );
  };
  for (const [file, full, app] of [
    ["infrastructure/production/docker/nginx.conf", true, false],
    ["services/backend/src/http.rs", true, true],
    ["infrastructure/production/blue-green/state/README.md", false, false],
    [
      "infrastructure/production/immutable/qualification-nginx.conf",
      true,
      false,
    ],
    ["infrastructure/production/blue-green/app/test_proxies.py", false, false],
    ["infrastructure/production/blue-green/app/Caddyfile", true, true],
  ]) {
    for (const [appOnly, expected] of [
      [false, full],
      [true, app],
    ]) {
      const fingerprint = (version) =>
        blueGreenDigest(sha, tree(file, version), appOnly);
      assert.equal(fingerprint(1) !== fingerprint(2), expected, file);
    }
  }
});
