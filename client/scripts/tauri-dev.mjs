import { spawn } from "node:child_process";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { startBrowserServer } from "../../tools/browser-server.mjs";
import { compilerCacheEnvironment } from "../../tools/compiler-cache.mjs";

export function tauriDevCommand(
  root,
  url,
  args = [],
  env = {},
  { appDataRoot, productName, runner, syncApiUrl } = {},
) {
  if (
    appDataRoot &&
    args.some(
      (arg) =>
        arg === "--config" ||
        arg.startsWith("--config=") ||
        arg.startsWith("-c"),
    )
  )
    throw new Error(
      "Custom Tauri configuration is not supported for isolated desktop development.",
    );
  const childEnv = { ...process.env, ...env };
  const syncKey = "SITUATE_DEV_SYNC_API_URL";
  for (const key of Object.keys(childEnv)) {
    if (key.toUpperCase() === syncKey) delete childEnv[key];
  }
  if (syncApiUrl !== undefined) childEnv[syncKey] = syncApiUrl;
  return {
    args: [
      "dev",
      "--config",
      JSON.stringify({
        productName,
        build: { beforeDevCommand: "", devUrl: url, runner },
        ...(appDataRoot
          ? { app: { appDirectoriesOverride: appDataRoot } }
          : {}),
      }),
      ...args,
    ],
    cwd: root,
    env: compilerCacheEnvironment(childEnv),
    stdio: "inherit",
  };
}

export async function runTauriDev({
  root,
  start,
  launch,
  args = [],
  env = {},
  appDataRoot,
  productName,
  runner,
  syncApiUrl,
}) {
  let child;
  let stopping;
  const stop = (signal) => {
    stopping = signal;
    child?.kill(signal);
  };
  const handlers = new Map(
    ["SIGINT", "SIGTERM", "SIGHUP"].map((signal) => [
      signal,
      () => stop(signal),
    ]),
  );
  for (const [signal, handler] of handlers) process.on(signal, handler);
  let server;
  try {
    server = await start();
    if (stopping) return 0;
    const command = tauriDevCommand(root, server.url, args, env, {
      appDataRoot,
      productName,
      runner,
      syncApiUrl,
    });
    console.log(`Development server: ${server.url}`);
    child = launch(command);
    return await new Promise((resolve, reject) => {
      child.once("error", reject);
      child.once("exit", (code, signal) => resolve(code ?? (signal ? 1 : 0)));
    });
  } finally {
    try {
      await server?.close();
    } finally {
      for (const [signal, handler] of handlers)
        process.removeListener(signal, handler);
    }
  }
}

export async function startTauriDev(
  root,
  env = {},
  args = process.argv.slice(2),
  { appDataRoot, productName, runner, syncApiUrl } = {},
) {
  const vite = await import("vite");
  return runTauriDev({
    root,
    env,
    appDataRoot,
    productName,
    runner,
    syncApiUrl,
    start: () =>
      startBrowserServer(vite, {
        root,
        configFile: resolve(root, "vite.config.ts"),
      }),
    launch: ({ args, ...options }) =>
      spawn(
        process.execPath,
        [
          fileURLToPath(import.meta.resolve("@tauri-apps/cli/tauri.js")),
          ...args,
        ],
        options,
      ),
    args,
  });
}
