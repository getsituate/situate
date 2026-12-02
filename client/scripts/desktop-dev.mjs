import { fileURLToPath } from "node:url";
import { startTauriDev } from "./tauri-dev.mjs";
import { desktopDevDataRoot } from "./desktop-dev-data.mjs";
import { desktopDevProductName } from "./desktop-dev-name.mjs";
import { dictationDevEnvironment } from "./dictation-dev-source.mjs";
import { macosDesktopDevRunner } from "./macos-desktop-dev.mjs";

export function desktopDevLaunch(args) {
  const prefix = "--dev-sync-api-url=";
  if (!args[0]?.startsWith(prefix)) return { args };
  return { args: args.slice(1), syncApiUrl: args[0].slice(prefix.length) };
}

if (import.meta.main) {
  const root = fileURLToPath(new URL("../app", import.meta.url));
  const productName = desktopDevProductName(root);
  const { args, syncApiUrl } = desktopDevLaunch(process.argv.slice(2));
  process.exitCode = await startTauriDev(
    root,
    dictationDevEnvironment(),
    args,
    {
      appDataRoot: await desktopDevDataRoot(root),
      syncApiUrl,
      productName,
      runner:
        process.platform === "darwin"
          ? macosDesktopDevRunner(root, productName)
          : undefined,
    },
  );
}
