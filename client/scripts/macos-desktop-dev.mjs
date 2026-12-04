import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  constants,
  copyFileSync,
  mkdirSync,
  realpathSync,
  rmSync,
} from "node:fs";
import { basename, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const runnerPath = fileURLToPath(import.meta.url);

export function macosDesktopDevRunner(root, productName) {
  const command = [process.execPath, runnerPath, root, productName];
  return {
    cmd: "cargo",
    args: [
      "--config",
      `target.'cfg(target_os = "macos")'.runner = ${JSON.stringify(command)}`,
    ],
  };
}

function bundleExecutable(root, productName, binary) {
  const target = resolve(root, "../target/desktop-dev");
  const profile = join(target, "debug");
  const stagedBinary = join(profile, basename(binary));
  const bundleName =
    Buffer.byteLength(productName) <= 251 ? productName : "Situate Dev";
  const worktree = createHash("sha256")
    .update(realpathSync(root))
    .digest("hex")
    .slice(0, 24);
  mkdirSync(profile, { recursive: true });
  copyFileSync(binary, stagedBinary, constants.COPYFILE_FICLONE);
  try {
    execFileSync(
      process.execPath,
      [
        fileURLToPath(import.meta.resolve("@tauri-apps/cli/tauri.js")),
        "bundle",
        "--debug",
        "--bundles",
        "app",
        "--ci",
        "--no-sign",
        "--no-binary-patching",
        "--config",
        JSON.stringify({
          identifier: `com.getsituate.dev.worktree-${worktree}`,
          productName: bundleName,
          bundle: { macOS: { bundleName: productName } },
        }),
      ],
      {
        cwd: root,
        env: { ...process.env, CARGO_TARGET_DIR: target },
        stdio: "inherit",
      },
    );
  } finally {
    rmSync(stagedBinary, { force: true });
  }
  return join(
    profile,
    "bundle",
    "macos",
    `${bundleName}.app`,
    "Contents",
    "MacOS",
    basename(binary),
  );
}

if (process.argv[1] && resolve(process.argv[1]) === runnerPath) {
  const [root, productName, binary, ...args] = process.argv.slice(2);
  const executable = bundleExecutable(root, productName, binary);
  // Cargo must keep owning the app process so Tauri can stop it on rebuild.
  process.execve(executable, [executable, ...args], process.env);
}
