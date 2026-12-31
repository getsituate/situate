import test from "node:test";
import assert from "node:assert/strict";
import { deliver, selection } from "./deliver.mjs";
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
  HOSTING_TOPOLOGY: "blue-green",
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
    execute: (action, input) => {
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
    execute: () => {
      throw new Error("interrupted");
    },
  });
  await assert.rejects(deliver("promote", env, failed), /interrupted/);
  assert.deepEqual(failed.calls, ["begin"]);
});

test("rejects implicit adoption, mismatched selection, setup and unprotected runs before writing", async () => {
  assert.throws(() => selection(env, { ready: false }), /migration revision/);
  assert.equal(
    selection({ ...env, BLUE_GREEN_MIGRATION_REVISION: sha }, { ready: false })
      .base,
    "migration",
  );
  for (const change of [
    { SELECTED_BASE: sha },
    { REPLACE_APP: "false" },
    { GITHUB_REF_PROTECTED: "false" },
    { GITHUB_RUN_ATTEMPT: "2" },
    { HOSTING_TOPOLOGY: "" },
    { BACKEND_ACTION: "prepare-package" },
  ]) {
    const run = runner();
    await assert.rejects(deliver("promote", { ...env, ...change }, run));
    assert.deepEqual(run.calls, []);
  }
});

test("blue-green and legacy deployments cannot authorize each other's publishers", async () => {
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
  assert.equal((await hostingReadiness(input)).ready, false);
  await assert.rejects(deploymentGate(input).check(), /legacy workflow/);
  assert.equal(
    (await hostingReadiness({ ...input, topology: "blue-green" })).ready,
    true,
  );
  record.task = "deploy";
  assert.equal(
    (await hostingReadiness({ ...input, topology: "blue-green" })).ready,
    false,
  );
});

test("slot digest includes runtime sources, not the legacy host or test files", () => {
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
    ["infrastructure/production/immutable/bake.sh", false, false],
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
