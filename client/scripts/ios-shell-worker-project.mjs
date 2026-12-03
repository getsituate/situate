import { lstatSync, realpathSync } from "node:fs";
import { join } from "node:path";
import { assertLocalPath } from "./ios-project-lock.mjs";

export const SHELL_BETA_BUNDLE = "com.getsituate.app";
export const SHELL_SMOKE_BUNDLE = "dev.situate.client.smoke";

export function shellKitInputs(root, directory) {
  const kit = realpathSync(directory);
  const resources = [
    "commandDictionary.plist",
    "extraCommandsDictionary.plist",
    "ShellNotices.txt",
  ].map((name) => join(kit, name));
  const frameworks = ["ios_system", "dash", "files", "shell", "text"].map(
    (name) => join(kit, `${name}.framework`),
  );
  for (const file of [
    ...resources,
    ...frameworks.map((path) =>
      join(
        path,
        path
          .split("/")
          .at(-1)
          .replace(/\.framework$/, ""),
      ),
    ),
  ]) {
    assertLocalPath(root, file);
    const stat = lstatSync(file);
    if (!stat.isFile() || stat.size === 0 || stat.size > 32 * 1024 * 1024)
      throw new Error("An iOS shell kit input is not a bounded regular file.");
  }
  return { resources, frameworks };
}

export function workerProjectSpec(
  source,
  paths,
  kit,
  { bundleId, team, signing, internalBetaEncryptionExempt = false } = {},
) {
  const beta = bundleId === SHELL_BETA_BUNDLE;
  if (
    (beta && team !== undefined && !/^[A-Z0-9]{10}$/.test(team)) ||
    (!beta && bundleId !== SHELL_SMOKE_BUNDLE)
  )
    throw new Error("Unexpected iOS shell worker identity.");
  if (internalBetaEncryptionExempt && !beta)
    throw new Error(
      "The encryption exemption only applies to the internal iOS beta.",
    );
  if (
    signing &&
    (!beta ||
      !/^[A-Z0-9]{10}$/.test(signing.team) ||
      !/^[A-F0-9]{40}$/.test(signing.identity))
  )
    throw new Error("Unexpected iOS distribution signing settings.");
  const signingSettings = (identifier) => {
    if (!signing) return [];
    const profile = signing.profiles[identifier];
    if (!/^[\da-f-]{36}$/i.test(profile ?? ""))
      throw new Error("Missing iOS distribution profile for an app target.");
    return [
      "        CODE_SIGN_STYLE: Manual",
      `        CODE_SIGN_IDENTITY: "${signing.identity}"`,
      `        DEVELOPMENT_TEAM: "${signing.team}"`,
      `        PROVISIONING_PROFILE_SPECIFIER: "${profile}"`,
    ];
  };
  const host = source.match(
    /^      PRODUCT_BUNDLE_IDENTIFIER: "?([\w.-]+)"?$/m,
  )?.[1];
  const version = source.match(
    /^        CFBundleShortVersionString: "?([\d.]+)"?$/m,
  )?.[1];
  const build = source.match(/^        CFBundleVersion: "([\d.]+)"$/m)?.[1];
  const floor = /^    iOS: [\d.]+$/m;
  if (host !== bundleId || !version || !build || !floor.test(source))
    throw new Error("Unexpected iOS shell worker bundle settings.");
  const { resources, frameworks } = shellKitInputs(paths.root, kit);
  source = source.replace(floor, "    iOS: 26.0");
  const inject = (anchor, entries) => {
    if (source.split(anchor).length !== 2)
      throw new Error("Unexpected iOS shell worker target settings.");
    source = source.replace(anchor, `${entries.join("\n")}\n${anchor}`);
  };
  if (internalBetaEncryptionExempt)
    inject(`        CFBundleVersion: "${build}"`, [
      "        ITSAppUsesNonExemptEncryption: false",
    ]);
  const workerSource = (name) =>
    JSON.stringify(join(paths.native, "ios-shell", name));
  inject("      - path: ../../PrivacyInfo.xcprivacy", [
    `      - path: ${workerSource("WorkerHost.swift")}`,
    `      - path: ${workerSource("WorkerWire.swift")}`,
  ]);
  inject("        ENABLE_BITCODE: false", [
    '        SWIFT_VERSION: "5.0"',
    "        EX_ENABLE_EXTENSION_POINT_GENERATION: YES",
    ...signingSettings(bundleId),
  ]);
  inject("      - sdk: CoreGraphics.framework", [
    "      - target: SituateShellWorker",
    "        embed: true",
    "        link: false",
    ...frameworks.map(
      (path) =>
        `      - framework: ${JSON.stringify(path)}\n        embed: true\n        link: false`,
    ),
  ]);
  const worker = [
    "  SituateShellWorker:",
    "    type: extensionkit-extension",
    "    platform: iOS",
    "    sources:",
    ...["Worker.swift", "WorkerWire.swift", "bridge.m"].map(
      (name) => `      - path: ${workerSource(name)}`,
    ),
    ...resources.map(
      (path) =>
        `      - path: ${JSON.stringify(path)}\n        buildPhase: resources`,
    ),
    "    settings:",
    "      base:",
    `        PRODUCT_BUNDLE_IDENTIFIER: ${bundleId}.shell-worker`,
    ...signingSettings(`${bundleId}.shell-worker`),
    ...(beta && team && !signing
      ? [
          `        DEVELOPMENT_TEAM: "${team}"`,
          "        CODE_SIGN_STYLE: Automatic",
        ]
      : []),
    ...(beta
      ? [
          "        SWIFT_ACTIVE_COMPILATION_CONDITIONS: $(inherited) SITUATE_TESTFLIGHT",
        ]
      : []),
    "        APPLICATION_EXTENSION_API_ONLY: YES",
    "        CLANG_ENABLE_OBJC_ARC: YES",
    "        EX_ENABLE_EXTENSION_POINT_GENERATION: YES",
    "        GENERATE_INFOPLIST_FILE: YES",
    "        INFOPLIST_KEY_CFBundleDisplayName: Situate",
    '        SWIFT_VERSION: "5.0"',
    `        SWIFT_OBJC_BRIDGING_HEADER: ${workerSource("WorkerBridge.h")}`,
    "        LD_RUNPATH_SEARCH_PATHS: $(inherited) @executable_path/../../Frameworks",
    `        MARKETING_VERSION: "${version}"`,
    `        CURRENT_PROJECT_VERSION: "${build}"`,
  ];
  if (source.includes("\nschemes:\n")) inject("\nschemes:\n", ["", ...worker]);
  else {
    if ([...source.matchAll(/^([a-zA-Z]+):/gm)].at(-1)?.[1] !== "targets")
      throw new Error("Unexpected generated iOS project tail.");
    source = `${source.trimEnd()}\n${worker.join("\n")}\n`;
  }
  return source;
}
