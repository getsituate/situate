import { spawn } from "node:child_process";
import { X509Certificate } from "node:crypto";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { startBrowserServer } from "../../tools/browser-server.mjs";
import { compilerCacheEnvironment } from "../../tools/compiler-cache.mjs";

const syncUrlEnv = "SITUATE_DEV_SYNC_API_URL";
const syncCaEnv = "SITUATE_DEV_SYNC_API_CA";
const syncNamespaceEnv = "SITUATE_DEV_SYNC_SERVICE_NAMESPACE";

function validSyncApi({ url, ca, namespace }) {
  const match = /^https:\/\/127\.0\.0\.1:([1-9][0-9]{0,4})$/u.exec(url);
  if (
    !match ||
    url !== match[0] ||
    Number(match[1]) > 65535 ||
    typeof ca !== "string" ||
    ca.length > 8192 ||
    typeof namespace !== "string" ||
    namespace.length !== 64 ||
    !/^[0-9a-f]{64}$/u.test(namespace)
  ) {
    return false;
  }
  const der = Buffer.from(ca, "base64");
  if (der.toString("base64") !== ca) return false;
  try {
    const cert = new X509Certificate(der);
    return cert.ca && cert.raw.equals(der);
  } catch {
    return false;
  }
}

export function tauriDevCommand(
  root,
  url,
  args = [],
  env = {},
  { appDataRoot, productName, runner, syncApi } = {},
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
  for (const key of Object.keys(childEnv)) {
    const upper = key.toUpperCase();
    if ([syncUrlEnv, syncCaEnv, syncNamespaceEnv].includes(upper))
      delete childEnv[key];
  }
  if (syncApi !== undefined) {
    if (!validSyncApi(syncApi))
      throw new Error("Invalid local sync API URL, CA, or service namespace.");
    childEnv[syncUrlEnv] = syncApi.url;
    childEnv[syncCaEnv] = syncApi.ca;
    childEnv[syncNamespaceEnv] = syncApi.namespace;
  }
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
  syncApi,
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
      syncApi,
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
  { appDataRoot, productName, runner, syncApi } = {},
) {
  const vite = await import("vite");
  return runTauriDev({
    root,
    env,
    appDataRoot,
    productName,
    runner,
    syncApi,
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
