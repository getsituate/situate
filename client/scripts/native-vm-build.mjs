import { createHash } from "node:crypto";
import {
  lstat,
  readFile,
  readdir,
  stat,
  unlink,
  writeFile,
} from "node:fs/promises";
import { availableParallelism } from "node:os";
import { workerBudget } from "../../tools/test-budget.mjs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import {
  AgentRunError,
  acquireBuildCache,
  childEnvironment,
  runChild,
} from "./agent-e2e-runtime.mjs";

async function frontendDigest(dist, run) {
  if (!(await lstat(dist)).isDirectory())
    throw new AgentRunError("blocked", "invalid-agent-frontend");
  const files = [];
  for (const entry of await readdir(dist, {
    recursive: true,
    withFileTypes: true,
  })) {
    if (entry.isDirectory()) continue;
    if (!entry.isFile())
      throw new AgentRunError("blocked", "invalid-agent-frontend");
    files.push(join(entry.parentPath, entry.name));
  }
  if (!files.includes(join(dist, "index.html"))) return undefined;
  const hash = createHash("sha256").update(run);
  for (const path of files.sort()) {
    const bytes = await readFile(path);
    hash.update(JSON.stringify([path, bytes.length])).update(bytes);
  }
  return hash.digest("hex");
}

async function reuseFrontend(marker, dist, run) {
  try {
    if (!(await lstat(marker)).isFile())
      throw new AgentRunError("blocked", "build-cache-ownership-mismatch");
    const expected = await readFile(marker, "utf8");
    await unlink(marker);
    if (expected === (await frontendDigest(dist, run))) return expected;
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
  }
}

export async function buildApp(
  isolated,
  options,
  environment,
  signal,
  {
    client = fileURLToPath(new URL("../", import.meta.url)),
    run = runChild,
  } = {},
) {
  const env = childEnvironment(isolated, environment, {
    build: true,
    nativeSmoke: options.nativeSmoke,
  });
  env.CARGO_BUILD_JOBS =
    environment.CARGO_BUILD_JOBS ??
    String(workerBudget(availableParallelism()));
  if (options.nativeSmoke) env.VITE_NATIVE_SMOKE = "1";
  if (options.syncAging) {
    // The local HTTPS smoke transport requires a debug-assertion build.
    env.CARGO_PROFILE_DEV_OPT_LEVEL = "2";
    env.CARGO_PROFILE_DEV_DEBUG = "0";
    env.CARGO_PROFILE_DEV_DEBUG_ASSERTIONS = "true";
  }
  if (options.syncWorkspaceOnly) {
    const { localSyncReleaseInputs } =
      await import("./local-sync-release-inputs.mjs");
    Object.assign(
      env,
      await localSyncReleaseInputs(isolated.buildRoot ?? isolated.root),
    );
  }
  const cli = join(client, "node_modules/@tauri-apps/cli/tauri.js");
  try {
    await stat(cli);
  } catch {
    throw new AgentRunError("blocked", "run-npm-ci-in-client");
  }
  const info = await run("rustc", ["-vV"], {
    cwd: client,
    env,
    signal,
    timeoutMs: 10000,
    capture: true,
  });
  const host = info.match(/^host: ([a-zA-Z0-9_-]+)$/m)?.[1];
  if (!host) throw new AgentRunError("blocked", "rust-host-unavailable");
  const cache = await acquireBuildCache(client, {
    signal,
    timeoutMs: options["build-timeout"] * 1000,
  });
  env.CARGO_HOME = cache.cargo;
  const target = cache.target;
  try {
    const frontendRun = options["frontend-run"];
    const marker = join(cache.root, ".agent-frontend");
    const dist = join(client, "app/dist");
    const reuse =
      frontendRun && (await reuseFrontend(marker, dist, frontendRun));
    const args = [
      cli,
      "build",
      ...(options.release ? [] : ["--debug"]),
      "--no-bundle",
      "--target",
      host,
      "--features",
      "native-smoke",
      "--config",
      "src-tauri/tests/smoke.conf.json",
      "--config",
      JSON.stringify({
        identifier: isolated.identifier,
        ...(reuse && { build: { beforeBuildCommand: "" } }),
        ...(options.syncWorkspaceOnly && {
          version: env.SITUATE_RELEASE_VERSION,
        }),
        app: { appDirectoriesOverride: isolated.root },
      }),
      "--",
      "--locked",
      "--target-dir",
      target,
    ];
    await run(
      process.execPath,
      [
        fileURLToPath(
          new URL("../../tools/run-coordinated.mjs", import.meta.url),
        ),
        "--resource",
        "build",
        "--",
        process.execPath,
        ...args,
      ],
      {
        cwd: join(client, "app"),
        env,
        signal,
        timeoutMs: options["build-timeout"] * 1000,
        buildDiagnostics: true,
      },
    );
    if (frontendRun) {
      const digest = reuse ?? (await frontendDigest(dist, frontendRun));
      if (!digest) throw new AgentRunError("blocked", "invalid-agent-frontend");
      await writeFile(marker, digest, { flag: "wx", mode: 0o600 });
    }
    return {
      executable: join(
        target,
        host,
        options.release ? "release" : "debug",
        "situate-client",
      ),
      release: cache.release,
    };
  } catch (error) {
    if (!error.cleanupUnsafe) await cache.release();
    throw error;
  }
}
