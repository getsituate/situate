import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { startTauriDev } from "./tauri-dev.mjs";
import { desktopDevDataRoot, isSyncProfile } from "./desktop-dev-data.mjs";
import { desktopDevProductName } from "./desktop-dev-name.mjs";
import { dictationDevEnvironment } from "./dictation-dev-source.mjs";
import { macosDesktopDevRunner } from "./macos-desktop-dev.mjs";

export function desktopDevLaunch(args) {
  const urlPrefix = "--dev-sync-api-url=";
  const caPrefix = "--dev-sync-api-ca=";
  const namespacePrefix = "--dev-sync-api-namespace=";
  const profilePrefix = "--dev-sync-profile=";
  const isSyncArg = (arg) => arg.startsWith("--dev-sync-");
  if (!args.some(isSyncArg)) return { args };
  const [url, ca, namespace, ...rest] = args;
  const explicitProfile = rest[0]?.startsWith(profilePrefix);
  const profile = explicitProfile
    ? rest.shift().slice(profilePrefix.length)
    : undefined;
  if (
    !url?.startsWith(urlPrefix) ||
    !ca?.startsWith(caPrefix) ||
    !namespace?.startsWith(namespacePrefix) ||
    rest.some(isSyncArg)
  ) {
    throw new Error(
      "Use one local sync API URL, CA, and service namespace together.",
    );
  }
  if (explicitProfile && !isSyncProfile(profile))
    throw new Error("Invalid local sync profile.");
  return {
    args: rest,
    ...(explicitProfile && { profile }),
    syncApi: {
      url: url.slice(urlPrefix.length),
      ca: ca.slice(caPrefix.length),
      namespace: namespace.slice(namespacePrefix.length),
    },
  };
}

if (import.meta.main) {
  const root = fileURLToPath(new URL("../app", import.meta.url));
  const {
    args,
    syncApi,
    profile = syncApi ? "primary" : undefined,
  } = desktopDevLaunch(process.argv.slice(2));
  const branchName = desktopDevProductName(root);
  const productName = profile ? `${branchName} (${profile})` : branchName;
  let releaseInputs;
  try {
    let version;
    if (profile) {
      const { localSyncReleaseInputs } =
        await import("./local-sync-release-inputs.mjs");
      releaseInputs = await mkdtemp(join(tmpdir(), "situate-local-sync-"));
      const release = await localSyncReleaseInputs(releaseInputs);
      Object.assign(process.env, release);
      version = release.SITUATE_RELEASE_VERSION;
      if (!args.includes("--no-watch")) args.unshift("--no-watch");
    }
    process.exitCode = await startTauriDev(
      root,
      dictationDevEnvironment(),
      args,
      {
        appDataRoot: await desktopDevDataRoot(root, profile),
        syncApi,
        profile,
        version,
        productName,
        runner:
          process.platform === "darwin"
            ? macosDesktopDevRunner(root, productName, { profile, version })
            : undefined,
      },
    );
  } finally {
    if (releaseInputs)
      await rm(releaseInputs, { recursive: true, force: true });
  }
}
