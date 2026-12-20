import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { generateKeyPairSync } from "node:crypto";
import { EventEmitter } from "node:events";
import { readFileSync } from "node:fs";
import { mkdtemp, mkdir, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { desktopDevLaunch } from "./desktop-dev.mjs";
import { desktopDevProductName } from "./desktop-dev-name.mjs";
import { macosDesktopDevRunner } from "./macos-desktop-dev.mjs";
import { runTauriDev, tauriDevCommand } from "./tauri-dev.mjs";

test("desktop launches use the current checkout branch in the product name", async (t) => {
  const checkout = await mkdtemp(join(tmpdir(), "situate dev name-"));
  t.after(() => rm(checkout, { recursive: true, force: true }));
  const root = join(checkout, "client", "app");
  await mkdir(root, { recursive: true });
  const git = (...args) => execFileSync("git", args, { cwd: checkout });
  assert.equal(desktopDevProductName(root), "Situate - dev");
  git("init", "--quiet", "--initial-branch=dev-build-app-name");
  const productName = desktopDevProductName(root);
  await runTauriDev({
    root,
    productName,
    runner: macosDesktopDevRunner(root, productName),
    start: async () => ({ url: "http://127.0.0.1:49152", close() {} }),
    launch: (command) => {
      const config = JSON.parse(command.args[2]);
      assert.equal(config.productName, "Situate - dev-build-app-name");
      const { cmd, args } = config.build.runner;
      assert.equal(cmd, "cargo");
      assert.equal(args[0], "--config");
      const prefix = `target.'cfg(target_os = "macos")'.runner = `;
      assert.ok(args[1].startsWith(prefix));
      assert.deepEqual(JSON.parse(args[1].slice(prefix.length)), [
        process.execPath,
        fileURLToPath(new URL("./macos-desktop-dev.mjs", import.meta.url)),
        root,
        "Situate - dev-build-app-name",
        "{}",
      ]);
      const child = new EventEmitter();
      queueMicrotask(() => child.emit("exit", 0, null));
      return child;
    },
  });
  git("symbolic-ref", "HEAD", "refs/heads/feature/desktop");
  assert.equal(desktopDevProductName(root), "Situate - feature-desktop");
});

test("launch uses the requested root, environment and running server URL", () => {
  const command = tauriDevCommand(
    "/worktrees/navigation design/client/workshop",
    "http://127.0.0.1:49152",
    ["--no-watch"],
    { SITUATE_WORKSHOP_WORKTREE: "navigation design" },
  );
  assert.equal(command.env.SITUATE_WORKSHOP_WORKTREE, "navigation design");
  assert.equal(command.cwd, "/worktrees/navigation design/client/workshop");
  assert.deepEqual(JSON.parse(command.args[2]), {
    build: { beforeDevCommand: "", devUrl: "http://127.0.0.1:49152" },
  });
  assert.deepEqual(command.args.slice(3), ["--no-watch"]);
});

const syncUrlKey = "SITUATE_DEV_SYNC_API_URL";
const syncCaKey = "SITUATE_DEV_SYNC_API_CA";
const syncNamespaceKey = "SITUATE_DEV_SYNC_SERVICE_NAMESPACE";
const selected = {
  namespace: "1a".repeat(32),
  url: "https://127.0.0.1:41231",
  ca: readFileSync(
    new URL(
      "../../tools/dev-tui/tests/fixtures/sync-first-ca.b64",
      import.meta.url,
    ),
    "utf8",
  ).trimEnd(),
};

test("only the explicit desktop URL, CA, and namespace reach the Tauri child", async (t) => {
  const ambient = {
    [syncUrlKey]: "https://127.0.0.1:49001",
    [syncCaKey]: "ambient-ca",
    [syncNamespaceKey]: "2b".repeat(32),
  };
  for (const [key, value] of Object.entries(ambient)) {
    const previous = process.env[key];
    process.env[key] = value;
    t.after(() => {
      if (previous === undefined) delete process.env[key];
      else process.env[key] = previous;
    });
  }
  const lowercase = Object.fromEntries(
    Object.entries(ambient).map(([key, value]) => [key.toLowerCase(), value]),
  );
  const launch = desktopDevLaunch([
    `--dev-sync-api-url=${selected.url}`,
    `--dev-sync-api-ca=${selected.ca}`,
    `--dev-sync-api-namespace=${selected.namespace}`,
    "--no-watch",
  ]);
  await runTauriDev({
    root: "/worktrees/desktop/client/app",
    ...launch,
    env: lowercase,
    start: async () => ({ url: "http://127.0.0.1:49152", close() {} }),
    launch: (command) => {
      assert.deepEqual(command.args.slice(3), ["--no-watch"]);
      assert.equal(command.env[syncUrlKey], selected.url);
      assert.equal(command.env[syncCaKey], selected.ca);
      assert.equal(command.env[syncNamespaceKey], selected.namespace);
      for (const key of Object.keys(lowercase))
        assert.equal(Object.hasOwn(command.env, key), false);
      const child = new EventEmitter();
      queueMicrotask(() => child.emit("exit", 0, null));
      return child;
    },
  });
  assert.deepEqual(desktopDevLaunch(["--no-watch"]), { args: ["--no-watch"] });
  for (const root of ["/client/app", "/client/workshop"]) {
    const command = tauriDevCommand(
      root,
      "http://127.0.0.1:49152",
      [],
      lowercase,
    );
    for (const key of [...Object.keys(ambient), ...Object.keys(lowercase)]) {
      assert.equal(Object.hasOwn(command.env, key), false);
    }
  }
  for (const [key, value] of Object.entries(ambient))
    assert.equal(process.env[key], value);
});

test("partial and duplicate sync arguments are rejected without forwarding them", () => {
  const url = `--dev-sync-api-url=${selected.url}`;
  const ca = `--dev-sync-api-ca=${selected.ca}`;
  const namespace = `--dev-sync-api-namespace=${selected.namespace}`;
  for (const args of [
    ["--dev-client-profile=secondary", url, ca],
    [url],
    [ca],
    [namespace],
    [url, ca],
    [url, ca, namespace, namespace],
    ["--no-watch", url, ca, namespace],
  ]) {
    assert.throws(
      () => desktopDevLaunch(args),
      /URL, CA, and service namespace together/,
    );
  }
});

test("desktop and sync arguments are independent", () => {
  assert.deepEqual(desktopDevLaunch(["--dev-client-profile=client-3"]), {
    args: [],
    profile: "client-3",
  });
  for (const profile of ["", "..", "client-2", "client-03", "client-3\n"]) {
    assert.throws(
      () => desktopDevLaunch([`--dev-client-profile=${profile}`]),
      /Invalid desktop profile/,
    );
  }
  assert.throws(
    () =>
      desktopDevLaunch([
        "--dev-client-profile=primary",
        "--dev-client-profile=secondary",
      ]),
    /Use one desktop profile/,
  );
});

test("additional clients keep separate data, credentials and build outputs without requiring sync", () => {
  const launch = desktopDevLaunch([
    "--dev-client-profile=client-3",
    `--dev-sync-api-url=${selected.url}`,
    `--dev-sync-api-ca=${selected.ca}`,
    `--dev-sync-api-namespace=${selected.namespace}`,
  ]);
  assert.equal(launch.profile, "client-3");
  assert.deepEqual(launch.args, []);
  const appRoot = "/client/app";
  const root = "/client/.desktop-sync-dev-data/client-3";
  const productName = "Situate - sync (3)";
  const version = "2026.12.4";
  const command = tauriDevCommand(
    appRoot,
    "http://127.0.0.1:49152",
    [],
    {},
    {
      ...launch,
      appDataRoot: root,
      productName,
      runner: macosDesktopDevRunner(appRoot, productName, {
        profile: launch.profile,
        version,
      }),
      version,
    },
  );
  assert.equal(command.env.SITUATE_DEV_SYNC_PROFILE, "client-3");
  assert.equal(command.env[syncNamespaceKey], selected.namespace);
  const config = JSON.parse(command.args[2]);
  assert.equal(config.version, "2026.12.4");
  assert.equal(config.identifier, "dev.situate.client.sync.client-3");
  assert.equal(config.productName, "Situate - sync (3)");
  const runnerArgs = config.build.runner.args[1];
  const prefix = `target.'cfg(target_os = "macos")'.runner = `;
  assert.deepEqual(JSON.parse(runnerArgs.slice(prefix.length)).slice(2), [
    "/client/app",
    "Situate - sync (3)",
    '{"profile":"client-3","version":"2026.12.4"}',
  ]);
  assert.deepEqual(config.app, { appDirectoriesOverride: root });
  const local = tauriDevCommand(
    appRoot,
    "http://127.0.0.1:49153",
    [],
    {},
    {
      profile: "primary",
      appDataRoot: "/client/.desktop-sync-dev-data/primary",
      version,
    },
  );
  assert.equal(
    JSON.parse(local.args[2]).identifier,
    "dev.situate.client.sync.primary",
  );
  assert.equal(local.env[syncNamespaceKey], undefined);
  assert.equal(
    local.env.CARGO_BUILD_BUILD_DIR,
    command.env.CARGO_BUILD_BUILD_DIR,
  );
  assert.equal(
    command.env.CARGO_TARGET_DIR,
    resolve(appRoot, "../target/desktop-dev/build/client-3"),
  );
  assert.equal(
    local.env.CARGO_TARGET_DIR,
    resolve(appRoot, "../target/desktop-dev/build/primary"),
  );
  assert.throws(
    () =>
      tauriDevCommand(
        "/client/app",
        "http://127.0.0.1:49152",
        [],
        {},
        { profile: "secondary" },
      ),
    /requires a version and data folder/,
  );
  const ordinary = tauriDevCommand(
    "/client/app",
    "http://127.0.0.1:49152",
    [],
    {
      situate_dev_sync_profile: "secondary",
    },
  );
  assert.equal(Object.hasOwn(ordinary.env, "situate_dev_sync_profile"), false);
});

test("the Tauri command rejects an invalid origin, CA, or namespace", () => {
  const { privateKey } = generateKeyPairSync("ec", {
    namedCurve: "prime256v1",
  });
  for (const syncApi of [
    { url: selected.url },
    { url: selected.url, ca: selected.ca },
    { ...selected, namespace: "" },
    { ...selected, namespace: selected.namespace.slice(1) },
    { ...selected, namespace: selected.namespace.toUpperCase() },
    { ...selected, namespace: `${selected.namespace}\n` },
    { ...selected, namespace: `g${selected.namespace.slice(1)}` },
    { ...selected, url: "http://127.0.0.1:41231" },
    { ...selected, url: `${selected.url}/` },
    { ...selected, ca: `${selected.ca}\n` },
    {
      ...selected,
      ca: privateKey
        .export({ type: "pkcs8", format: "der" })
        .toString("base64"),
    },
  ]) {
    assert.throws(
      () =>
        tauriDevCommand(
          "/client/app",
          "http://127.0.0.1:49152",
          [],
          {},
          { syncApi },
        ),
      { message: "Invalid local sync API URL, CA, or service namespace." },
    );
  }
});

for (const outcome of ["exit", "error", "signal"]) {
  test(`server is closed after child ${outcome}`, async () => {
    let closed = false;
    const initialHandlers = process.listenerCount("SIGTERM");
    const run = runTauriDev({
      root: "/worktrees/client/app",
      start: async () => ({
        url: "http://127.0.0.1:49152",
        close: async () => {
          closed = true;
        },
      }),
      launch: () => {
        const child = new EventEmitter();
        child.kill = (signal) => {
          assert.equal(signal, "SIGTERM");
          child.emit("exit", null, signal);
        };
        queueMicrotask(() => {
          if (outcome === "error")
            child.emit("error", new Error("spawn failed"));
          else if (outcome === "signal") process.emit("SIGTERM");
          else child.emit("exit", 7, null);
        });
        return child;
      },
    });
    if (outcome === "error") await assert.rejects(run, /spawn failed/);
    else assert.equal(await run, outcome === "exit" ? 7 : 1);
    assert.equal(closed, true);
    assert.equal(process.listenerCount("SIGTERM"), initialHandlers);
  });
}

test("cancellation during startup closes the server without launching Tauri", async () => {
  let closed = false;
  await runTauriDev({
    root: "/worktrees/client/app",
    start: async () => {
      process.emit("SIGTERM");
      return {
        close: async () => {
          closed = true;
        },
      };
    },
    launch: () => assert.fail("unexpected launch"),
  });
  assert.equal(closed, true);
});
