import { fileURLToPath } from "node:url";
import { startTauriDev } from "./tauri-dev.mjs";
import { desktopDevDataRoot } from "./desktop-dev-data.mjs";
import { desktopDevProductName } from "./desktop-dev-name.mjs";
import { dictationDevEnvironment } from "./dictation-dev-source.mjs";
import { macosDesktopDevRunner } from "./macos-desktop-dev.mjs";

const root = fileURLToPath(new URL("../app", import.meta.url));
const productName = desktopDevProductName(root);
process.exitCode = await startTauriDev(
  root,
  dictationDevEnvironment(),
  process.argv.slice(2),
  {
    appDataRoot: await desktopDevDataRoot(root),
    productName,
    runner:
      process.platform === "darwin"
        ? macosDesktopDevRunner(root, productName)
        : undefined,
  },
);
