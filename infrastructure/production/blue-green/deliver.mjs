import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { createInterface } from "node:readline";
import { appendFileSync } from "node:fs";
import { fileURLToPath, pathToFileURL } from "node:url";
import { deploymentGate } from "../hosting-deployment.mjs";
import {
  blueGreenDigest,
  hostingCommit,
  revisionPattern,
} from "../hosting-inputs.mjs";

const repo = "getsituate/situate";

function verify(env, git) {
  const sha = env.GITHUB_SHA;
  if (
    env.GITHUB_ACTIONS !== "true" ||
    env.GITHUB_REPOSITORY !== repo ||
    env.GITHUB_REF !== "refs/heads/main" ||
    env.GITHUB_REF_PROTECTED !== "true" ||
    env.GITHUB_WORKFLOW_REF !==
      `${repo}/.github/workflows/deploy-backend.yml@refs/heads/main` ||
    env.GITHUB_WORKFLOW_SHA !== sha ||
    env.GITHUB_SERVER_URL !== "https://github.com" ||
    env.GITHUB_RUN_ATTEMPT !== "1" ||
    !["push", "workflow_dispatch"].includes(env.GITHUB_EVENT_NAME) ||
    env.BACKEND_ACTION !== "rollout" ||
    !revisionPattern.test(sha ?? "") ||
    git(["rev-parse", "HEAD"]) !== sha ||
    git([
      "ls-remote",
      `https://github.com/${repo}.git`,
      "refs/heads/main",
    ]).split(/\s+/)[0] !== sha
  )
    throw new Error(
      "Blue-green delivery requires the latest protected main revision.",
    );
}

export function selection(env, record, digest = blueGreenDigest) {
  const revision = env.GITHUB_SHA;
  if (record.ready) return { needed: false };
  if (record.previous) {
    const replace =
      digest(record.previous, undefined, true) !==
      digest(revision, undefined, true);
    return { needed: true, replace, base: record.previous };
  }
  if (
    env.GITHUB_EVENT_NAME !== "workflow_dispatch" ||
    !Number.isSafeInteger(record.recoveryId) ||
    record.recoveryId < 1
  )
    throw new Error(
      "Recovery requires a manual rollout after reconciling the inactive deployment.",
    );
  return { needed: true, replace: true, base: `inactive-${record.recoveryId}` };
}

export async function promoteLocked(child, begin) {
  const closed = once(child, "close").catch(() => [null]);
  const lines = createInterface({ input: child.stdout })[
    Symbol.asyncIterator
  ]();
  child.stdin.on("error", () => child.kill());
  try {
    if ((await lines.next()).value !== "locked")
      throw new Error(
        "Cannot acquire publication locks or verify promotion inputs.",
      );
    await begin();
    child.stdin.end("promote\n");
    const result = await lines.next();
    if (result.value !== "complete" || (await closed)[0] !== 0)
      throw new Error(
        "Promotion unconfirmed. Reconcile the hosts and load balancer before retrying.",
      );
  } finally {
    child.stdin.end();
    await closed;
  }
}

function run(action, env, begin) {
  const common = [
    "HOME",
    "BACKEND_ACTION",
    "HCLOUD_TOKEN",
    "BLUE_GREEN_TARGET",
    "HOSTING_OPERATOR_KEY",
    "BACKEND_VOLUME_ID",
  ];
  const promote = [
    "GH_TOKEN",
    "GITHUB_ACTOR",
    "GITHUB_SHA",
    "GITHUB_RUN_ID",
    "BACKEND_IMAGE",
    "BACKEND_RECEIPT_SHA256",
    "BACKEND_FORMAT",
    "BACKEND_IMAGE_ID",
    "SELECTED_BINDING",
    "REPLACE_APP",
    "RELOAD_ORIGIN",
  ];
  const args = [
    "-B",
    fileURLToPath(new URL("delivery.py", import.meta.url)),
    action,
  ];
  const options = {
    env: {
      PATH: "/usr/bin:/bin",
      ...Object.fromEntries(
        [...common, ...(action === "promote" ? promote : [])].map((k) => [
          k,
          env[k],
        ]),
      ),
    },
    stdio: ["pipe", "pipe", "inherit"],
    timeout: action === "plan" ? 600_000 : 3000_000,
  };
  if (action === "promote")
    return promoteLocked(spawn("/usr/bin/python3", args, options), begin);
  return execFileSync("/usr/bin/python3", args, {
    ...options,
    encoding: "utf8",
  });
}

export async function deliver(
  action,
  env,
  {
    git = (args) =>
      execFileSync("/usr/bin/git", args, {
        encoding: "utf8",
        timeout: 30000,
        env: { PATH: "/usr/bin:/bin", GIT_TERMINAL_PROMPT: "0" },
      }).trim(),
    gate = deploymentGate({
      token: env.GH_TOKEN,
      revision: env.GITHUB_SHA,
      runId: env.GITHUB_RUN_ID,
    }),
    execute = run,
    digest,
    output = (line) => appendFileSync(env.GITHUB_OUTPUT, line + "\n"),
  } = {},
) {
  verify(env, git);
  const record = await gate.check();
  const plan = selection(env, record, digest);
  if (action === "plan") {
    output(`needed=${plan.needed}`);
    if (!plan.needed) return;
    const { image, binding } = JSON.parse(execute("plan", env));
    if (
      !/^ghcr\.io\/getsituate\/situate-backend@sha256:[0-9a-f]{64}$/.test(
        image,
      ) ||
      !/^[0-9a-f]{64}$/.test(binding)
    )
      throw new Error("Invalid serving image or binding.");
    output(`replace=${plan.replace}`);
    output(`image=${image}`);
    output(`binding=${binding}`);
    output(`base=${plan.base}`);
    return;
  }
  if (
    action !== "promote" ||
    !plan.needed ||
    env.SELECTED_BASE !== plan.base ||
    env.REPLACE_APP !== String(plan.replace) ||
    !/^[0-9a-f]{64}$/.test(env.SELECTED_BINDING ?? "")
  )
    throw new Error(
      "Deployment selection changed. Inspect the active deployment.",
    );
  const reload =
    record.recoveryId !== undefined ||
    !plan.replace ||
    git([
      "diff",
      "--name-only",
      "--end-of-options",
      hostingCommit(plan.base),
      hostingCommit(env.GITHUB_SHA),
      "--",
      "infrastructure/production/docker/nginx.conf",
    ]) !== "";
  await execute("promote", { ...env, RELOAD_ORIGIN: String(reload) }, () =>
    gate.begin(record),
  );
  await gate.succeed();
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  try {
    await deliver(process.argv[2], process.env);
  } catch (error) {
    console.error(
      error.status === undefined
        ? error.message
        : "Blue-green operation failed. Reconcile the hosts and load balancer before retrying.",
    );
    process.exitCode = 1;
  }
}
