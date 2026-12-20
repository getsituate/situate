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
import { readPrivateDotenv } from "./private-dotenv.mjs";

const runnerPath = fileURLToPath(import.meta.url);
const identityVariable = "SITUATE_MACOS_DEV_SIGNING_IDENTITY";

function signingIdentity(root, environment) {
  const value = Object.hasOwn(environment, identityVariable)
    ? environment[identityVariable]
    : environment.CI
      ? undefined
      : readPrivateDotenv(resolve(root, "../../.env"), [identityVariable])[
          identityVariable
        ];
  if (!value) return undefined;
  if (value.length !== 40 || !/^[0-9a-f]{40}$/iu.test(value))
    throw new Error(
      `${identityVariable} must be a SHA-1 certificate fingerprint.`,
    );
  return value;
}

function signBundle(bundle, identity, env) {
  try {
    execFileSync(
      "/usr/bin/codesign",
      ["--force", "--deep", "--sign", identity, "--timestamp=none", bundle],
      { env, stdio: "pipe" },
    );
    execFileSync(
      "/usr/bin/codesign",
      ["--verify", "--deep", "--strict", bundle],
      { env, stdio: "pipe" },
    );
  } catch {
    throw new Error(
      `Could not sign and verify the macOS development app. Check that ${identityVariable} selects an installed development certificate and that its keychain is unlocked.`,
    );
  }
}

export function macosDesktopDevRunner(root, productName, sync = {}) {
  const command = [
    process.execPath,
    runnerPath,
    root,
    productName,
    JSON.stringify(sync),
  ];
  return {
    cmd: "cargo",
    args: [
      "--config",
      `target.'cfg(target_os = "macos")'.runner = ${JSON.stringify(command)}`,
    ],
  };
}

function bundleExecutable(
  root,
  productName,
  binary,
  { profile, version },
  env,
) {
  const target = resolve(root, "../target/desktop-dev", profile ?? "");
  const debug = join(target, "debug");
  const stagedBinary = join(debug, basename(binary));
  const bundleName =
    Buffer.byteLength(productName) <= 251 ? productName : "Situate Dev";
  const worktree = createHash("sha256")
    .update(realpathSync(root))
    .digest("hex")
    .slice(0, 24);
  mkdirSync(debug, { recursive: true });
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
          identifier: profile
            ? `dev.situate.client.sync.${profile}`
            : `com.getsituate.dev.worktree-${worktree}`,
          version,
          productName: bundleName,
          bundle: { macOS: { bundleName: productName } },
        }),
      ],
      {
        cwd: root,
        env: { ...env, CARGO_TARGET_DIR: target },
        stdio: "inherit",
      },
    );
  } finally {
    rmSync(stagedBinary, { force: true });
  }
  return join(debug, "bundle", "macos", `${bundleName}.app`);
}

if (process.argv[1] && resolve(process.argv[1]) === runnerPath) {
  const [root, productName, sync, binary, ...args] = process.argv.slice(2);
  const identity = signingIdentity(root, process.env);
  const environment = { ...process.env };
  delete environment[identityVariable];
  const bundle = bundleExecutable(
    root,
    productName,
    binary,
    JSON.parse(sync),
    environment,
  );
  if (identity) {
    signBundle(bundle, identity, environment);
    console.log("Signed the macOS development app.");
  }
  const executable = join(bundle, "Contents", "MacOS", basename(binary));
  // Cargo must keep owning the app process so Tauri can stop it on rebuild.
  process.execve(executable, [executable, ...args], environment);
}
