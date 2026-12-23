import assert from "node:assert/strict";
import { existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { prepareDistributionProjectSpec } from "./apple-release.mjs";
import { acquireIosProject } from "./ios-project-lock.mjs";
import {
  SHELL_BETA_BUNDLE,
  workerProjectSpec,
} from "./ios-shell-worker-project.mjs";
import {
  checkPrerequisites,
  run,
  sessionPaths,
  syncAppIcons,
} from "./ios-xcode.mjs";

export async function verifyIosBetaBundle(
  app,
  { kit, version, build },
  options,
) {
  const worker = join(app, "Extensions", "SituateShellWorker.appex");
  const plist = async (directory) =>
    JSON.parse(
      await run(
        "/usr/bin/plutil",
        ["-convert", "json", "-o", "-", join(directory, "Info.plist")],
        { ...options, capture: true },
      ),
    );
  assert.deepEqual(
    readdirSync(join(app, "Extensions")).filter((name) =>
      name.endsWith(".appex"),
    ),
    ["SituateShellWorker.appex"],
  );
  assert(!existsSync(join(worker, "Frameworks")));
  assert.deepEqual(
    readdirSync(join(app, "Frameworks"))
      .filter((name) => name.endsWith(".framework"))
      .sort((a, b) => a.localeCompare(b, "en")),
    ["dash", "files", "ios_system", "shell", "text"].map(
      (name) => `${name}.framework`,
    ),
  );
  assert(existsSync(join(app, "PrivacyInfo.xcprivacy")));
  for (const [directory, bundle, executable] of [
    [app, SHELL_BETA_BUNDLE, "Situate"],
    [worker, `${SHELL_BETA_BUNDLE}.shell-worker`, "SituateShellWorker"],
  ]) {
    const metadata = await plist(directory);
    assert.equal(metadata.CFBundleIdentifier, bundle);
    assert.equal(metadata.CFBundleShortVersionString, version);
    assert.equal(metadata.CFBundleVersion, build);
    assert.equal(metadata.MinimumOSVersion, "26.0");
    assert.equal(metadata.DTPlatformName, "iphoneos");
    assert.equal(metadata.CFBundleExecutable, executable);
    const binary = join(directory, executable);
    assert.equal(
      await run("/usr/bin/lipo", ["-archs", binary], {
        ...options,
        capture: true,
      }),
      "arm64",
    );
    const bytes = readFileSync(binary);
    for (const marker of [
      "SITUATE_NATIVE_IOS_RUN_ID",
      "dev.situate.client.smoke",
    ])
      assert(
        !bytes.includes(marker),
        "The beta binary contains iOS smoke code",
      );
    if (directory === app)
      assert.equal(metadata.ITSAppUsesNonExemptEncryption, false);
    else assert(!Object.hasOwn(metadata, "ITSAppUsesNonExemptEncryption"));
    assert(!Object.hasOwn(metadata, "ITSEncryptionExportComplianceCode"));
  }
  assert.equal((await plist(worker)).CFBundleDisplayName, "Situate");
  const dash = join(app, "Frameworks", "dash.framework");
  assert.equal((await plist(dash)).MinimumOSVersion, "17.0");
  const dashBuild = await run(
    "/usr/bin/xcrun",
    ["vtool", "-show-build", "-arch", "arm64", join(dash, "dash")],
    { ...options, capture: true },
  );
  assert.match(dashBuild, /platform IOS\s+minos 17\.0\b/);
  const readCatalog = async (directory, name) =>
    JSON.parse(
      await run(
        "/usr/bin/plutil",
        ["-convert", "json", "-o", "-", join(directory, name)],
        { ...options, capture: true },
      ),
    );
  for (const name of [
    "commandDictionary.plist",
    "extraCommandsDictionary.plist",
  ])
    assert.deepEqual(
      await readCatalog(worker, name),
      await readCatalog(kit, name),
    );
  assert(
    readFileSync(join(worker, "ShellNotices.txt")).equals(
      readFileSync(join(kit, "ShellNotices.txt")),
    ),
  );
  return worker;
}

export function iosSyncNamespace(environment) {
  const value = environment.SITUATE_SYNC_SERVICE_NAMESPACE;
  assert.match(
    value ?? "",
    /^[0-9a-f]{64}$/u,
    "Invalid SITUATE_SYNC_SERVICE_NAMESPACE",
  );
  return value;
}

export async function buildIosBetaArchive({
  client,
  kit,
  version,
  build,
  environment,
  signing,
  signal,
}) {
  const paths = sessionPaths(client);
  const { env } = await checkPrerequisites(paths, {
    environment,
    signal,
    device: true,
  });
  env.SITUATE_IOS_SHELL_BETA = "app-store-connect";
  env.SITUATE_SYNC_SERVICE_NAMESPACE = iosSyncNamespace(environment);
  const unlock = acquireIosProject(paths.root, "ios-release-archive");
  const archive = join(paths.apple, "build", "situate-client_iOS.xcarchive");
  const options = { cwd: paths.app, env, signal };
  const overlay = JSON.stringify({
    identifier: SHELL_BETA_BUNDLE,
    productName: "Situate",
    version,
    bundle: { iOS: { minimumSystemVersion: "26.0", bundleVersion: build } },
  });
  try {
    assert(!existsSync(archive), "The iOS archive already exists");
    await run(
      process.execPath,
      [
        paths.cli,
        "ios",
        "init",
        "--ci",
        "--skip-targets-install",
        "--config",
        overlay,
      ],
      options,
    );
    const spec = join(paths.apple, "project.shell-beta.yml");
    const distribution = prepareDistributionProjectSpec(
      readFileSync(join(paths.apple, "project.yml"), "utf8"),
      {
        cli: paths.cli,
        toolBin: dirname(process.execPath),
      },
    );
    // Tauri forwards only selected variables to the archive's Xcode build phase.
    const phase = /^( +)(exec .*\bios xcode-script .+)$/gm;
    assert.equal([...distribution.matchAll(phase)].length, 1);
    const bound = distribution.replace(phase, (_, indent, command) => {
      const bindings = [
        "SITUATE_IOS_SHELL_BETA",
        "SITUATE_SYNC_SERVICE_NAMESPACE",
        "SITUATE_RELEASE_VERSION",
        "SITUATE_RELEASE_HISTORY_FILE",
        "SITUATE_RELEASE_HISTORY_SHA256",
        "SITUATE_MIGRATION_MINIMUM_VERSIONS",
      ]
        .filter((name) => env[name] !== undefined)
        .map(
          (name) =>
            `${indent}export ${name}='${env[name].replaceAll("'", "'\\''")}'`,
        );
      return [...bindings, `${indent}${command}`].join("\n");
    });
    writeFileSync(
      spec,
      workerProjectSpec(bound, paths, kit, {
        bundleId: SHELL_BETA_BUNDLE,
        signing,
        internalBetaEncryptionExempt: true,
      }),
    );
    await run("xcodegen", ["generate", "--spec", spec], options);
    syncAppIcons(paths);
    await run(
      process.execPath,
      [
        paths.cli,
        "ios",
        "build",
        "--ci",
        "--target",
        "aarch64",
        ...(signing ? ["--export-method", "app-store-connect"] : ["--no-sign"]),
        "--archive-only",
        "--features",
        "ios-shell-worker-beta,custom-protocol",
        "--config",
        overlay,
      ],
      options,
    );
    const app = join(archive, "Products", "Applications", "Situate.app");
    await verifyIosBetaBundle(app, { kit, version, build }, options);
    return archive;
  } finally {
    unlock();
  }
}
