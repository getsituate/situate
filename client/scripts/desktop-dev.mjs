import { fileURLToPath } from "node:url";
import { startTauriDev } from "./tauri-dev.mjs";
import { desktopDevDataRoot } from "./desktop-dev-data.mjs";
import { desktopDevProductName } from "./desktop-dev-name.mjs";
import { dictationDevEnvironment } from "./dictation-dev-source.mjs";
import { macosDesktopDevRunner } from "./macos-desktop-dev.mjs";

export function desktopDevLaunch(args) {
  const urlPrefix = "--dev-sync-api-url=";
  const caPrefix = "--dev-sync-api-ca=";
  const namespacePrefix = "--dev-sync-api-namespace=";
  const isSyncArg = (arg) => arg.startsWith("--dev-sync-api-");
  if (!args.some(isSyncArg)) return { args };
  const [url, ca, namespace, ...rest] = args;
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
  return {
    args: rest,
    syncApi: {
      url: url.slice(urlPrefix.length),
      ca: ca.slice(caPrefix.length),
      namespace: namespace.slice(namespacePrefix.length),
    },
  };
}

if (import.meta.main) {
  const root = fileURLToPath(new URL("../app", import.meta.url));
  const productName = desktopDevProductName(root);
  const { args, syncApi } = desktopDevLaunch(process.argv.slice(2));
  process.exitCode = await startTauriDev(
    root,
    dictationDevEnvironment(),
    args,
    {
      appDataRoot: await desktopDevDataRoot(root),
      syncApi,
      productName,
      runner:
        process.platform === "darwin"
          ? macosDesktopDevRunner(root, productName)
          : undefined,
    },
  );
}
