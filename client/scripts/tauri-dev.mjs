import { spawn } from "node:child_process";
import { X509Certificate } from "node:crypto";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { startBrowserServer } from "../../tools/browser-server.mjs";
import { compilerCacheEnvironment } from "../../tools/compiler-cache.mjs";
import { isDesktopProfile } from "./desktop-dev-data.mjs";

const syncUrlEnv = "SITUATE_DEV_SYNC_API_URL";
const syncCaEnv = "SITUATE_DEV_SYNC_API_CA";
const syncNamespaceEnv = "SITUATE_DEV_SYNC_SERVICE_NAMESPACE";
const syncProfileEnv = "SITUATE_DEV_SYNC_PROFILE";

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
  { appDataRoot, productName, runner, syncApi, profile, version } = {},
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
  if (
    profile !== undefined &&
    (!isDesktopProfile(profile) || !appDataRoot || !version)
  )
    throw new Error("A desktop profile requires a version and data folder.");
  if (version !== undefined && !/^\d{4}\.\d+\.\d+$/.test(version))
    throw new Error("Invalid desktop release version.");
  const childEnv = { ...process.env, ...env };
  for (const key of Object.keys(childEnv)) {
    const upper = key.toUpperCase();
    if (
      [syncUrlEnv, syncCaEnv, syncNamespaceEnv, syncProfileEnv].includes(upper)
    )
      delete childEnv[key];
  }
  if (syncApi !== undefined) {
    if (!validSyncApi(syncApi))
      throw new Error("Invalid local sync API URL, CA, or service namespace.");
    childEnv[syncUrlEnv] = syncApi.url;
    childEnv[syncCaEnv] = syncApi.ca;
    childEnv[syncNamespaceEnv] = syncApi.namespace;
  }
  if (profile) {
    childEnv[syncProfileEnv] = profile;
    const target = resolve(root, "../target/desktop-dev");
    childEnv.CARGO_TARGET_DIR = resolve(target, "build", profile);
    childEnv.CARGO_BUILD_BUILD_DIR = resolve(target, "build-cache");
  }
  return {
    args: [
      "dev",
      "--config",
      JSON.stringify({
        productName,
        version,
        build: { beforeDevCommand: "", devUrl: url, runner },
        ...(profile && { identifier: `dev.situate.client.sync.${profile}` }),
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
  profile,
  version,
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
      profile,
      version,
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
  { appDataRoot, productName, runner, syncApi, profile, version } = {},
) {
  const vite = await import("vite");
  return runTauriDev({
    root,
    env,
    appDataRoot,
    productName,
    runner,
    syncApi,
    profile,
    version,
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
