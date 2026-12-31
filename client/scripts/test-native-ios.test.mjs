import assert from "node:assert/strict";
import test from "node:test";
import { runInNewContext } from "node:vm";
import { createFixture, fixtureTargets } from "./ios-fixture.mjs";
import { createHash, randomUUID } from "node:crypto";
import {
  mkdtempSync,
  mkdirSync,
  existsSync,
  readFileSync,
  realpathSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { join, delimiter } from "node:path";
import { tmpdir } from "node:os";
import {
  BUNDLE,
  AppleTools,
  appleFailureDiagnostic,
  sanitizeAppleDiagnostic,
  isolatedEnvironment,
  buildSmokeApp,
  assertOwned,
  checkDefaults,
  claimContainer,
  coordinationStep,
  inspectContainers,
  enterBackground,
  firstBackgroundDue,
  launchPhase,
  nativeFailureStage,
  nativeCleanupError,
  readBackgroundOccurrence,
  regularBytes,
  releaseSmokeSession,
  smokeCoordinationEnvironment,
  smokeInitArgs,
  smokeFrontendBuildArgs,
  prepareSmokeFrontend,
  smokeSessionArgs,
  smokeProjectSpec,
  smokeTimeoutMs,
  requireSimulator,
  startProvider,
  toolData,
  validateSimulator,
} from "./test-native-ios.mjs";
import {
  SHELL_BETA_BUNDLE,
  SHELL_SMOKE_BUNDLE,
  workerProjectSpec,
} from "./ios-shell-worker-project.mjs";

test("the native frontend build enables only the smoke IPC trace configuration", (t) => {
  const root = directory(t);
  assert.deepEqual(smokeFrontendBuildArgs({ root }), [
    "run",
    "build",
    "--workspace",
    "@situate/client",
    "--",
    "--config",
    join(root, "scripts/native-ios-trace-vite.config.mjs"),
  ]);
});

test("only the second journey can reuse an unchanged smoke frontend from this verification", async (t) => {
  const root = directory(t);
  const paths = { root, app: join(root, "app") };
  const assets = join(paths.app, "dist/assets");
  mkdirSync(assets, { recursive: true });
  const script = join(assets, "app.js");
  const receipt = join(root, "frontend.sha256");
  let status = "# branch.oid abc123\n# branch.head (detached)";
  let builds = 0;
  const execute = async (command) => {
    if (command === "git") return status;
    assert.equal(command, "npm");
    builds++;
    writeFileSync(join(paths.app, "dist/index.html"), "<html></html>");
    writeFileSync(script, "traced");
  };
  const prepare = (duo, file = receipt) =>
    prepareSmokeFrontend(paths, {}, execute, file, duo);

  await prepare(false);
  await prepare(true);
  assert.equal(builds, 1);
  await prepare(true, join(root, "another-verification"));
  assert.equal(builds, 2);
  writeFileSync(script, "edited");
  await prepare(true);
  assert.equal(builds, 3);
  rmSync(join(paths.app, "dist/index.html"));
  await prepare(true);
  assert.equal(builds, 4);
  status += "\n? app/new-input.ts";
  await prepare(true);
  assert.equal(builds, 5);
  status = "# branch.oid abc123\n# branch.head (detached)";
  symlinkSync(script, join(assets, "link.js"));
  await assert.rejects(prepare(true), /Unsafe frontend build output/);
});

function directory(t) {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "native-ios-test-")));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  return root;
}
function metadata(root, kind, id, name = randomUUID()) {
  const path = join(root, kind, "Application", name);
  mkdirSync(path, { recursive: true });
  writeFileSync(
    join(path, ".com.apple.mobile_container_manager.metadata.plist"),
    `<?xml version="1.0"?><plist version="1.0"><dict><key>MCMMetadataIdentifier</key><string>${id}</string></dict></plist>`,
  );
  return path;
}

test("coordination claims the simulator before consuming a build slot", (t) => {
  const root = directory(t);
  const paths = { root, id: "fixture" };
  const id = "AAAAAAAA-AAAA-4AAA-AAAA-AAAAAAAAAAAA";
  assert.equal(coordinationStep(paths, id, {}), "worktree");
  assert.equal(
    coordinationStep(paths, id, {
      SITUATE_COORDINATED_WORKTREE: root,
      SITUATE_COORDINATED_IOS_SIMULATOR: randomUUID(),
      SITUATE_NATIVE_IOS_BUILD_HELD: "fixture",
    }),
    `ios-simulator:${id}`,
  );
  const held = {
    SITUATE_COORDINATED_WORKTREE: root,
    SITUATE_COORDINATED_IOS_SIMULATOR: id,
  };
  assert.equal(coordinationStep(paths, id, held), "build");
  assert.equal(
    coordinationStep(paths, id, {
      ...held,
      SITUATE_NATIVE_IOS_BUILD_HELD: "another",
    }),
    "build",
  );
  assert.equal(
    coordinationStep(paths, id, {
      ...held,
      SITUATE_NATIVE_IOS_BUILD_HELD: "fixture",
    }),
    null,
  );
});

test("simulator enrollment can isolate its Apple tool environment without a build lease", () => {
  const paths = { id: "012345abcdef" };
  const id = "AAAAAAAA-AAAA-4AAA-AAAA-AAAAAAAAAAAA";
  const environment = {
    PATH: "/synthetic/bin",
    SITUATE_NATIVE_IOS_BUILD_HELD: "",
  };
  assert.deepEqual(
    isolatedEnvironment(
      smokeCoordinationEnvironment(paths, `ios-simulator:${id}`, environment),
    ),
    {
      PATH: environment.PATH,
    },
  );
  assert.equal(
    isolatedEnvironment(
      smokeCoordinationEnvironment(paths, "build", environment),
    ).SITUATE_NATIVE_IOS_BUILD_HELD,
    paths.id,
  );
});

test("initial generation and existing project regeneration bind the smoke identity", () => {
  const paths = { cli: "/synthetic/tauri.js", root: "/synthetic/client" };
  const args = smokeInitArgs(paths);
  assert.deepEqual(args.slice(0, 5), [
    paths.cli,
    "ios",
    "init",
    "--ci",
    "--skip-targets-install",
  ]);
  assert.equal(args[5], "--config");
  assert.deepEqual(JSON.parse(args[6]), {
    identifier: BUNDLE,
    productName: "Situate Smoke",
  });
  const source = `name: situate-client
options:
  bundleIdPrefix: dev.situate.client
settingGroups:
  app:
    base:
      PRODUCT_NAME: Situate
      PRODUCT_BUNDLE_IDENTIFIER: dev.situate.client
      DEVELOPMENT_TEAM: ABC1234567
      CODE_SIGN_STYLE: Automatic
      "CODE_SIGN_IDENTITY[sdk=iphoneos*]": "iPhone Developer"
targets:
  situate-client_iOS:
    sources:
      - path: Externals
    dependencies:
      - framework: libapp.a
    preBuildScripts:
      - script: |
          npm run -- tauri ios xcode-script -v
        name: Build Rust Code
`;
  const prepared = smokeProjectSpec(source, paths);
  assert.ok(prepared.includes('bundleIdPrefix: "' + BUNDLE + '"'));
  assert.ok(prepared.includes('PRODUCT_BUNDLE_IDENTIFIER: "' + BUNDLE + '"'));
  assert.ok(prepared.includes("libiconv.tbd"));
  assert.ok(prepared.includes("scripts/ios-xcode-build.mjs"));
  assert.ok(
    prepared.includes("- path: ../../../../scripts/native-ios-background.m\n"),
  );
  assert.ok(
    prepared.includes('"CODE_SIGNING_ALLOWED[sdk=iphonesimulator*]": YES'),
  );
  for (const value of ["NO", "YES"]) {
    const existing = smokeProjectSpec(
      source.replace(
        "      PRODUCT_NAME:",
        `      "CODE_SIGNING_ALLOWED[sdk=iphonesimulator*]": ${value}\n      PRODUCT_NAME:`,
      ),
      paths,
    );
    assert.equal(
      (
        existing.match(/^ +"CODE_SIGNING_ALLOWED\[sdk=iphonesimulator\*\]/gm) ??
        []
      ).length,
      1,
    );
    assert.ok(
      existing.includes('"CODE_SIGNING_ALLOWED[sdk=iphonesimulator*]": YES'),
    );
    assert.ok(existing.includes("      DEVELOPMENT_TEAM: ABC1234567"));
    assert.ok(existing.includes("      CODE_SIGN_STYLE: Automatic"));
    assert.ok(
      existing.includes(
        '"CODE_SIGN_IDENTITY[sdk=iphoneos*]": "iPhone Developer"',
      ),
    );
  }
  for (const changed of [
    source.replace("PRODUCT_NAME:", "UNKNOWN:"),
    source.replace(
      "      PRODUCT_NAME:",
      '      "CODE_SIGNING_ALLOWED[sdk=iphonesimulator*]": NO\n      "CODE_SIGNING_ALLOWED[sdk=iphonesimulator*]": NO\n      PRODUCT_NAME:',
    ),
  ])
    assert.throws(
      () => smokeProjectSpec(changed, paths),
      /Unexpected generated iOS (?:project format|simulator signing settings)/,
    );
  assert.throws(
    () =>
      smokeProjectSpec(
        source.replace("PRODUCT_BUNDLE_IDENTIFIER:", "UNKNOWN:"),
        paths,
      ),
    /bundle settings/,
  );
});

test("the guarded smoke session serves bundled assets rather than proxying a development URL", () => {
  const args = smokeSessionArgs({ cli: "/synthetic/tauri.js" });
  assert.equal(
    args[args.indexOf("--features") + 1],
    "native-smoke,custom-protocol",
  );
  assert.ok(args.includes("--no-dev-server"));
  const config = JSON.parse(args[args.indexOf("--config") + 1]);
  assert.equal(config.identifier, BUNDLE);
  const duo = smokeSessionArgs(
    { cli: "/synthetic/tauri.js" },
    false,
    false,
    true,
  );
  assert.equal(
    duo[duo.indexOf("--features") + 1],
    "native-smoke,custom-protocol",
  );
  assert.equal(JSON.parse(duo.at(-1)).bundle.iOS.minimumSystemVersion, "26.0");
  assert.deepEqual(config.build, {
    beforeDevCommand: "",
    devUrl: null,
    beforeBuildCommand: "",
  });
});

test("the simulator project embeds the shell only when given a local kit", (t) => {
  const root = directory(t);
  const kit = join(root, "kit");
  mkdirSync(kit);
  for (const name of ["ios_system", "dash", "files", "shell", "text"]) {
    const framework = join(kit, `${name}.framework`);
    mkdirSync(framework);
    writeFileSync(join(framework, name), "synthetic framework");
  }
  for (const name of [
    "commandDictionary.plist",
    "extraCommandsDictionary.plist",
    "ShellNotices.txt",
  ])
    writeFileSync(join(kit, name), "synthetic resource");
  const source = `name: situate-client
options:
  bundleIdPrefix: dev.situate.client
  deploymentTarget:
    iOS: 17.0
settingGroups:
  app:
    base:
      PRODUCT_NAME: Situate
      PRODUCT_BUNDLE_IDENTIFIER: dev.situate.client
targets:
  situate-client_iOS:
    sources:
      - path: Externals
      - path: ../../PrivacyInfo.xcprivacy
    info:
      properties:
        CFBundleShortVersionString: 1.2.3
        CFBundleVersion: "1.2.8"
    settings:
      base:
        ENABLE_BITCODE: false
    dependencies:
      - framework: libapp.a
      - sdk: CoreGraphics.framework
    preBuildScripts:
      - script: |
          npm run -- tauri ios xcode-script -v
        name: Build Rust Code
`;
  const paths = {
    root,
    native: join(root, "src-tauri"),
    cli: join(root, "tauri.js"),
  };
  assert.doesNotMatch(smokeProjectSpec(source, paths), /dash\.framework/);
  assert.doesNotMatch(smokeSessionArgs(paths).join(" "), /ios-shell-preview/);
  const spec = smokeProjectSpec(source, paths, kit);
  assert.match(spec, /dash\.framework"\n {8}embed: true\n {8}link: false/);
  assert.match(
    spec,
    /extraCommandsDictionary\.plist"\n {8}buildPhase: resources/,
  );
  assert.match(
    smokeSessionArgs(paths, true).join(" "),
    /native-smoke,custom-protocol,ios-shell-preview/,
  );
  const workerSpec = smokeProjectSpec(source, paths, kit, true);
  assert.match(workerSpec, /deploymentTarget:\n {4}iOS: 26\.0/);
  const [host, extension] = workerSpec.split("\n  SituateShellWorker:\n");
  assert.match(host, /target: SituateShellWorker\n {8}embed: true/);
  assert.match(host, /WorkerHost\.swift/);
  assert.match(host, /dash\.framework/);
  assert.doesNotMatch(host, /bridge\.m/);
  assert.match(extension, /type: extensionkit-extension/);
  assert.match(extension, /INFOPLIST_KEY_CFBundleDisplayName: Situate\n/);
  assert.doesNotMatch(extension, /dash\.framework/);
  assert.ok(extension.includes("@executable_path/../../Frameworks"));
  assert.match(extension, /bridge\.m/);
  assert.doesNotMatch(workerSpec, /ITSAppUsesNonExemptEncryption/);
  const betaSource = source.replace(
    "PRODUCT_BUNDLE_IDENTIFIER: dev.situate.client",
    `PRODUCT_BUNDLE_IDENTIFIER: ${SHELL_BETA_BUNDLE}`,
  );
  const beta = workerProjectSpec(betaSource, paths, kit, {
    bundleId: SHELL_BETA_BUNDLE,
  });
  assert.doesNotMatch(beta, /ITSAppUsesNonExemptEncryption/);
  const declared = workerProjectSpec(betaSource, paths, kit, {
    bundleId: SHELL_BETA_BUNDLE,
    internalBetaEncryptionExempt: true,
  }).split("\n  SituateShellWorker:\n");
  assert.match(declared[0], /^ {8}ITSAppUsesNonExemptEncryption: false$/m);
  assert.doesNotMatch(declared[1], /ITSAppUsesNonExemptEncryption/);
  const signed = workerProjectSpec(betaSource, paths, kit, {
    bundleId: SHELL_BETA_BUNDLE,
    signing: {
      team: "AAAAAAAAAA",
      identity: "F".repeat(40),
      profiles: {
        [SHELL_BETA_BUNDLE]: "00000000-0000-4000-8000-000000000001",
        [`${SHELL_BETA_BUNDLE}.shell-worker`]:
          "00000000-0000-4000-8000-000000000002",
      },
    },
  }).split("\n  SituateShellWorker:\n");
  assert.match(signed[0], /CODE_SIGN_STYLE: Manual/);
  assert.match(
    signed[0],
    /PROVISIONING_PROFILE_SPECIFIER: "00000000-0000-4000-8000-000000000001"/,
  );
  assert.match(signed[1], /CODE_SIGN_STYLE: Manual/);
  assert.match(
    signed[1],
    /PROVISIONING_PROFILE_SPECIFIER: "00000000-0000-4000-8000-000000000002"/,
  );
  assert.throws(
    () =>
      workerProjectSpec(
        betaSource.replace(SHELL_BETA_BUNDLE, SHELL_SMOKE_BUNDLE),
        paths,
        kit,
        {
          bundleId: SHELL_SMOKE_BUNDLE,
          internalBetaEncryptionExempt: true,
        },
      ),
    /only applies to the internal iOS beta/,
  );
  const args = smokeSessionArgs(paths, true, true);
  assert.equal(
    args.at(-3),
    "native-smoke,custom-protocol,ios-shell-worker-preview",
  );
  assert.equal(JSON.parse(args.at(-1)).bundle.iOS.minimumSystemVersion, "26.0");
  assert.match(spec, /iOS: 17\.0/);
  assert.doesNotMatch(spec, /SituateShellWorker/);
  rmSync(join(kit, "dash.framework", "dash"));
  assert.throws(() => smokeProjectSpec(source, paths, kit), /ENOENT/);
});

test("the smoke deadline defaults to 15 minutes and allows a bounded cold build", () => {
  assert.equal(smokeTimeoutMs(), 900000);
  assert.equal(smokeTimeoutMs("3600"), 3600000);
  for (const invalid of ["", "0", "-1", "1.5", "3601", "3600ms"])
    assert.throws(() => smokeTimeoutMs(invalid), /between 1 and 3600 seconds/);
});

test("the simulator builds into the reserved products directory, booting only if needed", async () => {
  const simulatorId = randomUUID().toUpperCase();
  const products = join(tmpdir(), "smoke build products");
  const listing = (state) => ({
    structuredContent: {
      result: {
        simulators: [
          { simulatorId, state, runtime: "iOS 26.5", isAvailable: true },
        ],
      },
    },
  });
  for (const [state, duo] of [
    ["Shutdown", false],
    ["Booted", true],
  ]) {
    const calls = [];
    const timing = [];
    const app = await buildSmokeApp(
      {
        async call(name, args) {
          calls.push([name, args]);
          if (name === "list_sims") return listing(state);
        },
      },
      simulatorId,
      products,
      (event) => timing.push(event),
      duo,
    );
    assert.equal(app, join(products, "Situate Smoke.app"));
    assert.deepEqual(
      timing.map(({ stage, status }) => `${stage}:${status}`),
      [
        ...(state === "Shutdown"
          ? ["simulator-boot:running", "simulator-boot:passed"]
          : []),
        "xcode-build:running",
        "xcode-build:passed",
      ],
    );
    assert.ok(timing.at(-1).durationMs >= 0);
    assert.deepEqual(
      calls.map(([name]) => name),
      state === "Shutdown"
        ? ["list_sims", "boot_sim", "build_sim"]
        : ["list_sims", "build_sim"],
    );
    assert.deepEqual(calls[0][1], { enabled: true });
    if (state === "Shutdown") assert.deepEqual(calls[1][1], { simulatorId });
    assert.deepEqual(calls.at(-1)[1].extraArgs, [
      "CODE_SIGNING_ALLOWED=YES",
      "CODE_SIGNING_REQUIRED=YES",
      "CODE_SIGN_IDENTITY=-",
      "AD_HOC_CODE_SIGNING_ALLOWED=YES",
      "CODE_SIGN_STYLE=Manual",
      "DEVELOPMENT_TEAM=",
      "CARGO_PROFILE_DEV_DEBUG=0",
      ...(duo ? ["IPHONEOS_DEPLOYMENT_TARGET=26.0"] : []),
      `CONFIGURATION_BUILD_DIR=${products}`,
    ]);
  }
  const refused = [];
  await assert.rejects(
    buildSmokeApp(
      {
        async call(name) {
          refused.push(name);
          if (name === "list_sims") return listing("Shutdown");
          throw new Error("boot-refused");
        },
      },
      simulatorId,
      products,
    ),
    /boot-refused/,
  );
  assert.deepEqual(refused, ["list_sims", "boot_sim"]);
  for (const state of ["Booting", "Shutting Down", "Creating"]) {
    const calls = [];
    await assert.rejects(
      buildSmokeApp(
        {
          async call(name) {
            calls.push(name);
            return listing(state);
          },
        },
        simulatorId,
        products,
      ),
      /unavailable or busy/,
    );
    assert.deepEqual(calls, ["list_sims"]);
  }
});

test("project session is released even when unverified cleanup retains the simulator reservation", (t) => {
  const root = directory(t);
  const reservation = join(root, "simulator.lock");
  mkdirSync(reservation);
  let released = 0;
  const runId = randomUUID();
  const simulatorId = randomUUID();
  assert.throws(
    () =>
      releaseSmokeSession({
        cleanupFailed: true,
        reserved: true,
        reservation,
        unlock: () => released++,
        runId,
        simulatorId,
      }),
    (error) => {
      assert.equal(error.code, "ios-cleanup-unverified");
      assert.equal(error.runId, runId);
      assert.equal(error.simulatorId, simulatorId);
      return true;
    },
  );
  assert.equal(released, 1);
  assert.ok(existsSync(reservation));
  releaseSmokeSession({
    cleanupFailed: false,
    reserved: true,
    reservation,
    unlock: () => released++,
  });
  assert.equal(released, 2);
  assert.equal(existsSync(reservation), false);
});

test("build children inherit only explicit queue markers and validated Cargo jobs", () => {
  const original = {
    PATH: "/synthetic/bin",
    HOME: "/synthetic/home",
    SITUATE_COORDINATED_WORKTREE: "/synthetic/worktree",
    SITUATE_COORDINATED_DESKTOP: "1",
    SITUATE_WORKTREE_WAIT_MS: "17",
    SITUATE_NATIVE_IOS_BUILD_HELD: "abcdef012345",
    CARGO_BUILD_JOBS: "4",
    OPENAI_API_KEY: "PRIVATE_KEY",
    AWS_SECRET_ACCESS_KEY: "PRIVATE_SECRET",
    SIMCTL_CHILD_HOME: "/private/other",
    HTTP_PROXY: "https://private.invalid",
  };
  const clean = isolatedEnvironment(original);
  for (const key of [
    "SITUATE_COORDINATED_WORKTREE",
    "SITUATE_COORDINATED_DESKTOP",
    "SITUATE_WORKTREE_WAIT_MS",
    "SITUATE_NATIVE_IOS_BUILD_HELD",
    "CARGO_BUILD_JOBS",
  ])
    assert.equal(clean[key], original[key]);
  for (const key of [
    "OPENAI_API_KEY",
    "AWS_SECRET_ACCESS_KEY",
    "SIMCTL_CHILD_HOME",
    "HTTP_PROXY",
  ])
    assert.equal(Object.hasOwn(clean, key), false);
  for (const jobs of ["0", "-1", "4;command", "secret"])
    assert.throws(
      () => isolatedEnvironment({ CARGO_BUILD_JOBS: jobs }),
      /parallelism/,
    );
});

test("Apple failure evidence distinguishes exit, signal and the unchanged RPC size limit without private values", () => {
  const raw =
    "\\u001b[31mFATAL ERROR: heap allocation failed\\u001b[0m\nsource /Users/PRIVATE_PERSON/Private Project/source.swift\nendpoint https://private.invalid/path?token=PRIVATE_QUERY\nAuthorization: Bearer PRIVATE_TOKEN\nOPENAI_API_KEY=PRIVATE_KEY\n" +
    "a".repeat(64);
  const diagnostic = appleFailureDiagnostic(
    { reason: "server-exit", tool: "build_sim", code: 137, signal: "SIGKILL" },
    raw,
  );
  assert.equal(diagnostic.exitCode, 137);
  assert.equal(diagnostic.signal, "SIGKILL");
  assert.equal(diagnostic.tool, "build_sim");
  assert.ok(diagnostic.stderr.includes("heap allocation failed"));
  assert.ok(!JSON.stringify(diagnostic).includes("PRIVATE"));
  assert.ok(!diagnostic.stderr.includes("a".repeat(64)));
  const limit = appleFailureDiagnostic(
    {
      reason: "rpc-output-limit",
      tool: "build_sim",
      bufferedCharacters: 16 * 1024 * 1024 + 1,
    },
    "",
  );
  assert.equal(limit.reason, "rpc-output-limit");
  assert.ok(limit.bufferedCharacters > 16 * 1024 * 1024);
  assert.equal(
    sanitizeAppleDiagnostic("partial-private-data\nsafe error", true),
    "safe error",
  );
  assert.ok(sanitizeAppleDiagnostic("x".repeat(20000)).length <= 2048);
});

async function fakeApple(t, body) {
  const root = directory(t);
  writeFileSync(
    join(root, "xcodebuildmcp"),
    "#!" + process.execPath + "\n" + body,
    { mode: 0o700 },
  );
  const apple = new AppleTools(
    { PATH: root + delimiter + process.env.PATH },
    AbortSignal.timeout(10000),
  );
  t.after(() => apple.close());
  return apple;
}

test("stdio supervisor preserves a sanitized SDK exit code and stderr instead of a generic ended error", async (t) => {
  const apple = await fakeApple(
    t,
    'process.stderr.write("FATAL ERROR: synthetic SDK failure\\nsource /Users/PRIVATE_PERSON/private.swift\\n"); process.exit(23);',
  );
  let failure;
  await assert.rejects(apple.initialize(), (error) => {
    failure = error;
    return error.code === "apple-server-exit";
  });
  await apple.close();
  assert.equal(failure.diagnostic.exitCode, 23);
  assert.equal(failure.diagnostic.signal, null);
  assert.ok(failure.diagnostic.stderr.includes("synthetic SDK failure"));
  assert.ok(!failure.diagnostic.stderr.includes("PRIVATE_PERSON"));
});

test("failed Apple tools report sanitized structured simulator diagnostics", async (t) => {
  const apple = await fakeApple(
    t,
    `require("node:readline").createInterface({ input: process.stdin }).on("line", (line) => {
      const { id } = JSON.parse(line);
      console.log(JSON.stringify({ jsonrpc: "2.0", id, result: {
        structuredContent: { result: { didError: true, error: "Failed to install app.",
          diagnostics: { errors: [{ message: "IXErrorDomain: operation failed at /Users/PRIVATE_PERSON/smoke.app" }] }
        } }
      } }));
    });`,
  );
  await assert.rejects(apple.call("install_app_sim"), (error) => {
    assert.equal(error.code, "apple-tool-error");
    assert.equal(error.diagnostic.tool, "install_app_sim");
    assert.match(
      error.diagnostic.stderr,
      /IXErrorDomain: operation failed at \[path\]/,
    );
    assert.doesNotMatch(error.diagnostic.stderr, /PRIVATE_PERSON/);
    return true;
  });
});

test("cancelling an in-flight Home action drains its MCP session", async (t) => {
  const apple = await fakeApple(
    t,
    `let pendingTool;
    require("node:readline").createInterface({ input: process.stdin }).on("line", (line) => {
      const { id, method, params } = JSON.parse(line);
      if (method === "tools/call") pendingTool = params.name;
      if (method === "test/receipt")
        console.log(JSON.stringify({ jsonrpc: "2.0", id, result: pendingTool }));
    });`,
  );
  const controller = new AbortController();
  const pressing = apple.pressHome(controller.signal);
  const cancelled = assert.rejects(pressing, { name: "TimeoutError" });
  assert.equal(await apple.rpc("test/receipt"), "button");
  controller.abort(new DOMException("Home deadline elapsed", "TimeoutError"));
  await cancelled;
  assert.notEqual(apple.child.signalCode ?? apple.child.exitCode, null);
  await assert.rejects(apple.call("list_sims"));
});

test("RPC output overflow is reported distinctly without increasing the buffer limit", async (t) => {
  const apple = await fakeApple(
    t,
    'process.stdout.write("x".repeat(16 * 1024 * 1024 + 65536)); setInterval(()=>{},1000);',
  );
  let failure;
  await assert.rejects(apple.initialize(), (error) => {
    failure = error;
    return error.code === "apple-rpc-output-limit";
  });
  await apple.close();
  assert.equal(failure.diagnostic.reason, "rpc-output-limit");
  assert.ok(failure.diagnostic.bufferedCharacters > 16 * 1024 * 1024);
});

test("simulator selection requires a UUID and never accepts a shell or implicit destination", () => {
  assert.equal(
    validateSimulator("123e4567-e89b-42d3-a456-426614174000"),
    "123E4567-E89B-42D3-A456-426614174000",
  );
  for (const value of [
    undefined,
    "booted",
    "iPhone",
    "--help",
    "id;erase",
    "../device",
  ])
    assert.throws(() => validateSimulator(value));
});

test("fixtures target only booted iOS devices with this checkout's app and a local Documents directory", async (t) => {
  const root = directory(t);
  const paths = { native: root, id: "here", root };
  writeFileSync(join(root, "tauri.conf.json"), '{"identifier":"example.app"}');
  const device = {
    name: "Phone",
    runtime: "iOS 27.3",
    simulatorId: randomUUID().toUpperCase(),
    isAvailable: true,
    state: "Booted",
  };
  const reserved = randomUUID().toUpperCase();
  const devices = [
    { ...device, simulatorId: reserved },
    { ...device, state: "Shutdown" },
    { ...device, runtime: "watchOS 27" },
    { ...device, isAvailable: false },
    device,
  ];
  const list = () =>
    fixtureTargets(paths, devices, reserved, (id) => {
      assert.equal(id, device.simulatorId);
      return root;
    });
  for (const id of [BUNDLE, "example.app", "example.app.dev.wother"]) {
    metadata(root, "Bundle", id);
    metadata(root, "Data", id);
  }
  const data = metadata(root, "Data", "example.app.dev.where");
  const documents = join(data, "Documents");
  mkdirSync(documents);
  assert.deepEqual(await list(), []);
  metadata(root, "Bundle", "example.app.dev.where");
  const targets = await list();
  assert.equal(targets.length, 1);
  assert.equal(targets[0].documents, documents);
  assert.match(targets[0].label, /Phone · iOS 27.3/);
  assert.equal(targets[0].bundle, "example.app.dev.where");
  await assert.rejects(
    createFixture(paths, () => targets, reserved, null, "Other"),
    /unavailable/,
  );
  rmSync(documents, { recursive: true });
  symlinkSync(root, documents);
  await assert.rejects(list(), /Documents folder/);
});

function simulatorFixture(t) {
  const root = directory(t);
  const documents = join(root, "Documents");
  const bundle = "example.app.dev.where";
  const target = { id: randomUUID(), label: "Phone", documents, bundle };
  const support = join(root, "Library", "Application Support", bundle);
  const registry = join(support, "workspaces-v1.json");
  mkdirSync(documents);
  mkdirSync(support, { recursive: true });
  const generated = [];
  const binary = join(root, "custom-build", "situate-fixtures");
  let running = false;
  function execute(program, args, options) {
    if (program === "/usr/bin/xcrun") {
      assert.deepEqual(args, [
        "simctl",
        "spawn",
        target.id,
        "launchctl",
        "list",
      ]);
      return {
        status: 0,
        stdout: `PID\tStatus\tLabel\n127\t0\tUIKitApplication:${bundle}other[123]\n${running ? "123" : "-"}\t0\tUIKitApplication:${bundle}[abc][rb-legacy]\n`,
      };
    }
    assert.equal(options.cwd, root);
    if (program === "cargo") {
      assert.equal(args[0], "build");
      assert.ok(args.includes("--locked"));
      return {
        status: 0,
        stdout: [
          {
            reason: "compiler-artifact",
            target: { name: "dependency", kind: ["bin"] },
            executable: "wrong",
          },
          {
            reason: "compiler-artifact",
            target: { name: "situate-fixtures", kind: ["bin"] },
            executable: binary,
          },
          { reason: "build-finished", success: true },
        ]
          .map((message) => JSON.stringify(message))
          .join("\n"),
      };
    }
    assert.equal(program, binary);
    generated.push(args);
    const marker = join(args[2], args.at(-1), ".situate");
    mkdirSync(marker, { recursive: true });
    writeFileSync(
      join(marker, "workspace.json"),
      JSON.stringify({ version: 1, id: randomUUID() }),
    );
    return { status: 0 };
  }
  return {
    root,
    registry,
    documents,
    generated,
    execute,
    setRunning(value) {
      running = value;
    },
    target,
    binary,
    run: (name, template = "another-template", invoke = execute) =>
      createFixture(
        { root },
        () => [target],
        target.id,
        template,
        name,
        invoke,
      ),
  };
}

test("the generator uses the current container when Xcode reinstalls the app during compilation", async (t) => {
  const { root, target, generated, execute, registry } = simulatorFixture(t);
  const next = join(root, "replacement");
  const documents = join(next, "Documents");
  let installed = target;
  await createFixture(
    { root },
    () => [installed],
    target.id,
    "used-workspace",
    "Garden",
    (...args) => {
      const result = execute(...args);
      if (args[0] === "cargo") {
        rmSync(target.documents, { recursive: true });
        mkdirSync(documents, { recursive: true });
        mkdirSync(join(next, "Library"));
        installed = { ...target, documents };
      }
      return result;
    },
  );
  assert.deepEqual(generated, [
    ["create", "used-workspace", documents, "Garden"],
  ]);
  assert.equal(existsSync(target.documents), false);
  assert.equal(existsSync(registry), false);
  const updated = join(
    next,
    "Library",
    "Application Support",
    target.bundle,
    "workspaces-v1.json",
  );
  assert.equal(JSON.parse(readFileSync(updated)).known[0].handle, "Garden");
});

test("creating a simulator fixture updates only the known list and allows idempotent registration", async (t) => {
  const { registry, documents, run, generated } = simulatorFixture(t);
  const other = {
    id: "ios-documents:Prior",
    name: "Prior",
    handle: "Prior",
    kind: "ios-documents",
    display: "Prior",
  };
  writeFileSync(
    registry,
    JSON.stringify({ version: 1, known: [other], restore: [other] }),
  );
  await run("My test");
  await run("My test", null);
  assert.deepEqual(generated, [
    ["create", "another-template", documents, "My test"],
  ]);
  assert.deepEqual(JSON.parse(readFileSync(registry)), {
    version: 1,
    restore: [other],
    known: [
      other,
      {
        id: "ios-documents:My test",
        name: "My test",
        handle: "My test",
        kind: "ios-documents",
        display:
          '{"key":"native.provider.documents.path","params":{"path":"My test"}}',
      },
    ],
  });
});

test("registration leaves a running app alone, including a launch during creation", async (t) => {
  const { registry, run, generated, execute, setRunning, binary } =
    simulatorFixture(t);
  await assert.rejects(
    run("Busy", "template", (...args) => {
      const result = execute(...args);
      if (args[0] === "cargo") setRunning(true);
      return result;
    }),
    /Stop Situate/,
  );
  setRunning(false);
  await assert.rejects(
    run("Unknown", "template", (...args) =>
      args[0] === "cargo" ? execute(...args) : { status: 1 },
    ),
    /Cannot verify/,
  );
  await assert.rejects(
    run("Malformed", "template", (...args) =>
      args[0] === "cargo"
        ? execute(...args)
        : { status: 0, stdout: "PID Status Label\n123 0     \n456 0 Other" },
    ),
    /Cannot read the simulator process list/,
  );
  assert.equal(generated.length, 0);
  await assert.rejects(
    run("Existing", "template", (...args) => {
      const result = execute(...args);
      if (args[0] === binary) setRunning(true);
      return result;
    }),
    /could not add.*Stop Situate/,
  );
  assert.equal(existsSync(registry), false);
  setRunning(false);
  await run("Existing", null);
  const state = JSON.parse(readFileSync(registry));
  assert.deepEqual(state.restore, []);
  assert.equal(state.known[0].handle, "Existing");
  assert.equal(generated.length, 1);
});

test("invalid registry data, generation failure and linked folders never replace simulator state", async (t) => {
  const { root, registry, documents, run, generated, execute, binary } =
    simulatorFixture(t);
  for (const invalid of [
    "{",
    '{"version":2,"known":[],"restore":[]}',
    '{"version":1,"known":[],"restore":[{}]}',
    '{"version":1,"known":[{}],"known":[],"restore":[]}',
    '{"version":1,"known":[],"restore":[],"extra":false}',
    String.raw`{"version":1,"known":[{"id":"a","\u0069d":"b","handle":"a","kind":"local","name":"A","display":"A"}],"restore":[]}`,
  ]) {
    writeFileSync(registry, invalid);
    await assert.rejects(run("Skip"));
    assert.equal(readFileSync(registry, "utf8"), invalid);
  }
  rmSync(registry);
  await assert.rejects(
    run("Unbuilt", "template", () => ({ status: 1 })),
    /build/,
  );
  await assert.rejects(
    run("Partial", "template", (...args) =>
      args[0] === binary ? { status: 1 } : execute(...args),
    ),
    /generator/,
  );
  await assert.rejects(run("../outside", null), /not a path/);
  mkdirSync(join(root, ".situate"));
  symlinkSync(root, join(documents, "Linked"));
  await assert.rejects(run("Linked", null), /workspace folder/);
  assert.equal(existsSync(registry), false);
  symlinkSync(join(root, "unused"), registry);
  await assert.rejects(run("Skip"), /Unsafe/);
  assert.equal(existsSync(join(root, "unused")), false);
  assert.deepEqual(generated, []);
});

test("container inspection returns only exact smoke metadata and never opens app contents", async (t) => {
  const root = directory(t);
  const other = metadata(root, "Data", "private.application");
  writeFileSync(join(other, "private.txt"), "PRIVATE_BYTES");
  const data = metadata(root, "Data", BUNDLE);
  const bundle = metadata(root, "Bundle", BUNDLE);
  assert.deepEqual(await inspectContainers(root), {
    data: [data],
    bundle: [bundle],
  });
  assert.equal(
    readFileSync(join(other, "private.txt"), "utf8"),
    "PRIVATE_BYTES",
  );
});

test("container metadata is bounded and symlinks are rejected without modifying targets", async (t) => {
  const root = directory(t);
  const data = metadata(root, "Data", BUNDLE);
  const target = join(root, "target");
  writeFileSync(target, "PRIVATE_TARGET");
  const path = join(data, ".com.apple.mobile_container_manager.metadata.plist");
  rmSync(path);
  symlinkSync(target, path);
  await assert.rejects(inspectContainers(root), /safely inspect/);
  assert.equal(readFileSync(target, "utf8"), "PRIVATE_TARGET");
  rmSync(path);
  writeFileSync(path, "x".repeat(1048577));
  await assert.rejects(inspectContainers(root), /safely inspect/);
});

test("a broken metadata link cannot masquerade as an absent container", async (t) => {
  const root = directory(t);
  const data = metadata(root, "Data", BUNDLE);
  const path = join(data, ".com.apple.mobile_container_manager.metadata.plist");
  rmSync(path);
  symlinkSync(join(root, "missing"), path);
  await assert.rejects(inspectContainers(root), /safely inspect/);
});

test("inspection refuses excessive inventories and duplicate smoke containers", async (t) => {
  const duplicate = directory(t);
  metadata(duplicate, "Data", BUNDLE);
  metadata(duplicate, "Data", BUNDLE);
  await assert.rejects(inspectContainers(duplicate), /safely inspect/);
  const large = directory(t);
  for (let index = 0; index < 513; index++)
    mkdirSync(join(large, "Data/Application", String(index)), {
      recursive: true,
    });
  await assert.rejects(inspectContainers(large), /safely inspect/);
});

test("an ownership claim is exclusive, run-bound and rejects aliased markers", (t) => {
  const root = directory(t);
  const id = randomUUID();
  claimContainer(root, id);
  assertOwned(root, id);
  assert.throws(() => claimContainer(root, id));
  assert.throws(() => assertOwned(root, randomUUID()));
  const marker = join(root, ".native-ios-smoke-owner");
  rmSync(marker);
  const target = join(root, "target");
  writeFileSync(target, JSON.stringify({ version: 1, runId: id }));
  symlinkSync(target, marker);
  assert.throws(() => assertOwned(root, id));
  assert.throws(() => regularBytes(target, 1));
});

test("simulator discovery rejects unavailable, busy and non-iOS destinations", () => {
  const simulatorId = randomUUID().toUpperCase();
  const result = (device) => ({
    structuredContent: {
      result: {
        simulators: [
          {
            simulatorId,
            runtime: "iOS 18.6",
            state: "Shutdown",
            isAvailable: true,
            ...device,
          },
        ],
      },
    },
  });
  requireSimulator(result({}), simulatorId);
  for (const device of [
    { isAvailable: false },
    { runtime: "watchOS 11" },
    { state: "Creating" },
    { simulatorId: randomUUID() },
  ])
    assert.throws(() => requireSimulator(result(device), simulatorId));
});

test("Apple defaults and artifact queries must resolve the exact explicit session", () => {
  const expected = {
    projectPath: "/synthetic/project.xcodeproj",
    scheme: "synthetic",
    simulatorId: randomUUID(),
    derivedDataPath: "/synthetic/output",
    bundleId: BUNDLE,
  };
  const output = {
    structuredContent: {
      data: { currentProfile: "test", profiles: { test: expected } },
    },
  };
  checkDefaults(output, expected);
  assert.throws(() =>
    checkDefaults(output, { ...expected, bundleId: "private.application" }),
  );
  const appPath =
    "/synthetic/output/Build/Products/debug-iphonesimulator/Situate Smoke.app";
  const built = {
    structuredContent: {
      schema: "xcodebuildmcp.output.app-path",
      schemaVersion: "2",
      didError: false,
      error: null,
      data: {
        request: { platform: "iOS Simulator" },
        summary: { status: "SUCCEEDED", target: "simulator" },
        artifacts: { appPath },
      },
    },
  };
  const bundle = {
    structuredContent: {
      schema: "xcodebuildmcp.output.bundle-id",
      schemaVersion: "2",
      didError: false,
      error: null,
      data: { artifacts: { appPath, bundleId: BUNDLE } },
    },
  };
  assert.equal(toolData(built).appPath, appPath);
  assert.equal(toolData(bundle).bundleId, BUNDLE);
  assert.deepEqual(toolData(bundle), { appPath, bundleId: BUNDLE });
  assert.deepEqual(toolData(output), output.structuredContent.data);
});

async function provider(t, shellPreview = false, shellWorker = false) {
  const runId = randomUUID();
  const supervisor = "a".repeat(64);
  const broker = await startProvider(
    runId,
    supervisor,
    shellPreview,
    shellWorker,
  );
  t.after(() => broker.close());
  const post = (path, body, token = broker.token) =>
    fetch(new URL(path, broker.url), {
      method: "POST",
      headers: {
        authorization: `Bearer ${token}`,
        "content-type": "application/json",
        "x-situate-test-kind": "main",
      },
      body: JSON.stringify(body),
    });
  return { broker, post, runId, supervisor };
}
function decode(text) {
  const events = text
    .split("\n")
    .filter((line) => line.startsWith("data: "))
    .map((line) => JSON.parse(line.slice(6)));
  return events.at(-1).response;
}

test("local provider drives file and captured native plugin descriptors without live forwarding", async (t) => {
  const { post } = await provider(t);
  const name =
    "plugin_" +
    createHash("sha256")
      .update("native-ios-worker")
      .digest("hex")
      .slice(0, 16) +
    "_record";
  const tools = ["write", "read", name].map((name) => ({
    type: "function",
    name,
    parameters: { type: "object" },
  }));
  const input = [
    {
      role: "user",
      content: [
        {
          type: "input_text",
          text: 'Run the checks.\n\nReferenced workspace files (path data):\n[{"kind":"live","path":"ios-reference.txt"}]',
        },
        {
          type: "input_text",
          text: "Synthetic iOS attachment: retained Unicode 🌍\n",
        },
        {
          type: "input_image",
          image_url: "data:image/png;base64,c3ludGhldGlj",
        },
      ],
    },
  ];
  for (const [expectedName, output] of [
    ["write", "saved"],
    ["read", "Synthetic native iOS note\n"],
    [name, "Synthetic iOS Worker effect recorded."],
  ]) {
    const response = await post("/v1/responses", {
      model: "gpt-4.1-mini",
      stream: true,
      tools,
      input,
    });
    assert.equal(response.status, 200);
    const result = decode(await response.text());
    assert.equal(result.usage.total_tokens, 40);
    const call = result.output[0];
    assert.equal(call.type, "function_call");
    assert.equal(call.name, expectedName);
    if (expectedName === "write")
      assert.deepEqual(JSON.parse(call.arguments), {
        path: "ios-smoke-note.txt",
        text: "Synthetic native iOS note\n",
        expectedRevision: null,
      });
    input.push(call, {
      type: "function_call_output",
      call_id: call.call_id,
      output,
    });
  }
  const done = await post("/v1/responses", {
    model: "gpt-4.1-mini",
    stream: true,
    tools,
    input,
  });
  assert.equal(done.status, 200);
  assert.equal(decode(await done.text()).output[0].type, "message");
  assert.equal(
    (await post("/v1/responses", { model: "other", stream: true, input: [] }))
      .status,
    400,
  );
  assert.equal(
    (
      await post("/v1/responses", {
        model: "gpt-4.1-mini",
        stream: true,
        input,
        tools: tools.slice(0, 2),
      })
    ).status,
    400,
  );
  assert.equal((await post("/v1/responses?token=private", {})).status, 400);
});

async function verifyShellFixture(t, shellWorker) {
  const { broker, post } = await provider(t, true, shellWorker);
  const worker = `plugin_${createHash("sha256").update("native-ios-worker").digest("hex").slice(0, 16)}_record`;
  const tools = ["write", "read", worker, "shell"].map((name) => ({
    type: "function",
    name,
  }));
  const input = [
    {
      role: "user",
      content: [
        {
          type: "input_text",
          text: '[{"kind":"live","path":"ios-reference.txt"}]',
        },
        {
          type: "input_text",
          text: "Synthetic iOS attachment: retained Unicode",
        },
        {
          type: "input_image",
          image_url: "data:image/png;base64,c3ludGhldGlj",
        },
      ],
    },
  ];
  let advertisedTools = tools;
  const response = async () => {
    const reply = await post("/v1/responses", {
      model: "gpt-4.1-mini",
      stream: true,
      input,
      tools: advertisedTools,
    });
    assert.equal(reply.status, 200);
    return decode(await reply.text()).output[0];
  };
  const result = (command, beforeHistoryRevision, afterHistoryRevision) =>
    JSON.stringify({
      commandResult: { Ok: command },
      beforeHistoryRevision,
      afterHistoryRevision,
      reconciliationError: null,
    });
  for (const [name, output, backgrounded] of [
    ["write", "saved"],
    ["read", "Synthetic native iOS note\n"],
    [worker, "Synthetic iOS Worker effect recorded."],
    ["shell", result({ exitCode: 0, stdout: { text: "keep\n" } }, "a", "b")],
    [
      "shell",
      result({ outcome: shellWorker ? "cancelled" : "timedOut" }, "b", "c"),
      shellWorker,
    ],
    [
      "shell",
      result(
        { exitCode: 0, stdout: { text: "keep\nother\nentered\n" } },
        "c",
        "c",
      ),
    ],
  ]) {
    const call = await response();
    assert.equal(call.name, name);
    input.push(call, {
      type: "function_call_output",
      call_id: call.call_id,
      output,
    });
    if (backgrounded) {
      advertisedTools = tools.filter(({ name }) => name !== worker);
      broker.resumeForeground();
    }
  }
  assert.equal((await response()).type, "message");
}

test("the shell fixture verifies history and continues after a timeout", (t) =>
  verifyShellFixture(t, false));
test("the shell fixture verifies history after backgrounding that stops the Worker", (t) =>
  verifyShellFixture(t, true));

test("the iOS fixture reports a rejected shell result without exposing its contents", async (t) => {
  const { broker, post, runId, supervisor } = await provider(t, true);
  const worker = `plugin_${createHash("sha256").update("native-ios-worker").digest("hex").slice(0, 16)}_record`;
  const rejected = await post("/v1/responses", {
    model: "gpt-4.1-mini",
    stream: true,
    tools: ["write", worker, "shell"].map((name) => ({ name })),
    input: [
      { type: "function_call", name: "shell", call_id: "call_1" },
      {
        type: "function_call_output",
        call_id: "call_1",
        output: JSON.stringify({
          commandResult: { Err: "spawnFailed" },
          beforeHistoryRevision: "synthetic-before",
          afterHistoryRevision: "synthetic-after",
          reconciliationError: "Private test path",
        }),
      },
    ],
  });
  assert.equal(rejected.status, 400);
  const launchId = randomUUID();
  const report = await post("/report", {
    version: 1,
    runId,
    launchId,
    phase: "exercise",
    qualification: "debug",
    supervisorSha256: supervisor,
    passed: false,
    fixture: { failure: "Untrusted detail" },
  });
  assert.equal(report.status, 200);
  assert.deepEqual(
    (await broker.report(launchId, AbortSignal.timeout(1000))).fixture,
    {
      requests: 1,
      failure: "shell-result",
      shell: {
        request: 1,
        outcome: null,
        error: "spawnFailed",
        exitCode: null,
        reconciled: false,
        historyAdvanced: true,
        stdoutIncomplete: false,
      },
      waitingForForeground: false,
    },
  );
});

test("the local iOS provider requires attachments and a path-only workspace reference", async (t) => {
  const { post } = await provider(t);
  const tools = [
    "write",
    "read",
    `plugin_${createHash("sha256").update("native-ios-worker").digest("hex").slice(0, 16)}_record`,
  ].map((name) => ({ type: "function", name }));
  const reference = '[{"kind":"live","path":"ios-reference.txt"}]';
  const inlineContents = "Synthetic iOS referenced source\n";
  const attachment = "Synthetic iOS attachment: retained Unicode 🌍\n";
  for (const [description, text, attachedText] of [
    ["contents instead of a reference", inlineContents, attachment],
    [
      "contents alongside a reference",
      `${reference}\n${inlineContents}`,
      attachment,
    ],
    ["missing text attachment", reference, ""],
  ]) {
    const response = await post("/v1/responses", {
      model: "gpt-4.1-mini",
      stream: true,
      tools,
      input: [
        {
          role: "user",
          content: [
            { type: "input_text", text },
            { type: "input_text", text: attachedText },
            {
              type: "input_image",
              image_url: "data:image/png;base64,c3ludGhldGlj",
            },
          ],
        },
      ],
    });
    assert.equal(response.status, 400, description);
  }
});

test("native reports require authentication, current run, launch identity and artifact digest", async (t) => {
  const { broker, post, runId, supervisor } = await provider(t);
  const launchId = randomUUID();
  const report = {
    version: 1,
    runId,
    launchId,
    phase: "exercise",
    passed: true,
    qualification: "debug",
    supervisorSha256: supervisor,
  };
  assert.equal((await post("/report", report, "wrong")).status, 401);
  assert.equal(
    (await post("/report", { ...report, runId: randomUUID() })).status,
    400,
  );
  assert.equal(
    (await post("/report", { ...report, supervisorSha256: "b".repeat(64) }))
      .status,
    400,
  );
  assert.equal((await post("/report", report)).status, 200);
  assert.equal(
    (await broker.report(launchId, AbortSignal.timeout(1000))).providerRequests,
    0,
  );
  assert.equal((await post("/report", report)).status, 400);
  const abort = new AbortController();
  const pending = broker.report(randomUUID(), abort.signal);
  abort.abort();
  await assert.rejects(pending, /deadline/);
});

test("onboarding model discovery authenticates the synthetic key and serves one model list", async (t) => {
  const broker = await startProvider(randomUUID(), "a".repeat(64));
  t.after(() => broker.close());
  const models = new URL("/v1/models", broker.url);
  const headers = { Authorization: `Bearer ${broker.token}` };
  broker.startPhase("onboarding");
  assert.equal((await fetch(models)).status, 401);
  const list = await fetch(models, { headers });
  assert.equal(list.status, 200);
  assert.deepEqual(await list.json(), { data: [{ id: "gpt-4o-mini" }] });
  assert.equal((await fetch(models, { headers })).status, 400);
});

const modelCheck = {
  model: "gpt-4o-mini",
  stream: true,
  input: [
    {
      role: "system",
      content:
        "Verify that this connection can answer. Reply briefly. Do not use tools or initiate other work.",
    },
    {
      role: "user",
      content: [
        {
          type: "input_text",
          text: "Reply briefly to confirm that this connection can answer.",
        },
      ],
    },
  ],
};

test("First Day reuses the saved connection and the workspace refreshes its model list once", async (t) => {
  const { broker, post, runId, supervisor } = await provider(t);
  const discover = () =>
    fetch(new URL("/v1/models", broker.url), {
      headers: { authorization: `Bearer ${broker.token}` },
    });
  for (const phase of ["onboarding", "resume", "guided"]) {
    broker.startPhase(phase);
    if (phase === "onboarding") assert.equal((await discover()).status, 200);
    if (phase !== "guided")
      assert.equal((await post("/v1/responses", modelCheck)).status, 200);
    const launchId = randomUUID();
    const response = await post("/report", {
      version: 1,
      runId,
      launchId,
      phase,
      passed: true,
      qualification: "debug",
      supervisorSha256: supervisor,
    });
    assert.equal(response.status, 200);
    const report = await broker.report(launchId, AbortSignal.timeout(1000));
    assert.equal(report.modelLists, 1);
    assert.equal(report.onboardingRequests, phase === "onboarding" ? 1 : 2);
    assert.equal(report.providerRequests, 0);
  }
  broker.startPhase("exercise");
  const refreshed = await discover();
  assert.equal(refreshed.status, 200);
  assert.deepEqual(await refreshed.json(), {
    data: [{ id: "gpt-4o-mini" }, { id: "gpt-4.1-mini" }],
  });
  assert.equal((await discover()).status, 400);
  assert.equal((await post("/v1/responses", modelCheck)).status, 400);
});

test("First Day rejects workspace content and repeated model checks", async (t) => {
  for (const replay of [false, true]) {
    const { broker, post } = await provider(t);
    broker.startPhase("onboarding");
    await fetch(new URL("/v1/models", broker.url), {
      headers: { authorization: `Bearer ${broker.token}` },
    });
    const check = structuredClone(modelCheck);
    if (replay) assert.equal((await post("/v1/responses", check)).status, 200);
    else
      check.input[1].content.push({
        type: "input_text",
        text: "Synthetic workspace note",
      });
    assert.equal((await post("/v1/responses", check)).status, 400);
  }
});

test("an onboarding failure is reported before any seeded workspace can open", async () => {
  const calls = [];
  const source = readFileSync(
    new URL("../app/src-tauri/tests/support/mobile-smoke.js", import.meta.url),
    "utf8",
  );
  await runInNewContext(source, {
    window: {
      __TAURI_INTERNALS__: {
        async invoke(command, args) {
          calls.push([command, args]);
          if (command === "mobile_smoke_info") return { phase: "onboarding" };
          if (command === "mobile_smoke_progress") return;
          if (command !== "mobile_smoke_finish") assert.fail(command);
        },
      },
      nativeSmokeWait: {},
      mobileOnboardingSmoke: {
        async exercise(_info, stage) {
          await stage("onboarding-connect");
          throw new Error("Synthetic setup failure");
        },
      },
    },
  });
  assert.deepEqual(
    calls.map(([command]) => command),
    ["mobile_smoke_info", "mobile_smoke_progress", "mobile_smoke_finish"],
  );
  assert.equal(calls[1][1].checkpoints[0][0], "onboarding-connect");
  assert.equal(calls.at(-1)[1].failure, "onboarding-connect");
  assert.equal(nativeFailureStage("onboarding-connect"), "onboarding-connect");
});

test("mobile workspace entries need no kind field and failures retain the static operation stage", async () => {
  const calls = [];
  const workspace = {
    id: "ios-documents:Native iOS fixture",
    name: "Native iOS fixture",
    display: "Synthetic workspace",
  };
  const invoke = async (command, args) => {
    calls.push([command, args]);
    if (command === "mobile_smoke_info")
      return { phase: "exercise", workspaceName: workspace.name };
    if (command === "smoke_parent")
      return { id: "ios-documents:", name: "Documents", display: "Documents" };
    if (command === "smoke_create_fixture") return true;
    if (command === "mobile_smoke_progress") return;
    if (command === "workspace_snapshot")
      return { ready: true, current: workspace };
    if (command === "mobile_smoke_prepare")
      throw new Error("Synthetic preparation failure");
    if (command === "mobile_smoke_finish") return;
    assert.fail("Unexpected command");
  };
  const source = readFileSync(
    new URL("../app/src-tauri/tests/support/mobile-smoke.js", import.meta.url),
    "utf8",
  );
  await runInNewContext(source, {
    window: {
      __TAURI_INTERNALS__: { invoke },
      nativeSmokeWait: {
        wait: async (probe) => {
          const value = await probe();
          assert.ok(value);
          return value;
        },
      },
      mobileOnboardingSmoke: { unfinished: async () => {} },
    },
  });
  assert.deepEqual(
    calls.map(([command]) => command),
    [
      "mobile_smoke_info",
      "mobile_smoke_progress",
      "smoke_parent",
      "smoke_create_fixture",
      "workspace_snapshot",
      "mobile_smoke_progress",
      "mobile_smoke_prepare",
      "mobile_smoke_finish",
    ],
  );
  assert.equal(calls.at(-1)[1].failure, "workspace-prepare");
  const { checkpoints } = calls.at(-3)[1];
  assert.deepEqual(
    Array.from(checkpoints, ([stage]) => stage),
    ["onboarding-reopen", "workspace-prepare"],
  );
  assert.ok(checkpoints.every(([, time]) => Number.isSafeInteger(time)));
});

test("opening a migrated queue must remain inactive and retain its draft before new work is admitted", async () => {
  const calls = [];
  const workspace = {
    id: "ios-documents:Native iOS fixture",
    name: "Native iOS fixture",
  };
  const invoke = async (command, args) => {
    calls.push([command, args]);
    if (command === "mobile_smoke_info")
      return { phase: "exercise", workspaceName: workspace.name };
    if (command === "smoke_parent") return { id: "ios-documents:" };
    if (
      command === "smoke_create_fixture" ||
      command === "mobile_smoke_prepare" ||
      command === "mobile_smoke_finish"
    )
      return;
    if (command === "workspace_snapshot")
      return { ready: true, current: workspace };
    if (command === "mobile_smoke_progress") return;
    if (command === "ai_conversation_snapshot")
      return {
        taskActive: true,
        record: { draft: "written by A", runtime: { runs: [] } },
      };
    assert.fail("Migration verification admitted unexpected work");
  };
  const source = readFileSync(
    new URL("../app/src-tauri/tests/support/mobile-smoke.js", import.meta.url),
    "utf8",
  );
  await runInNewContext(source, {
    window: {
      __TAURI_INTERNALS__: { invoke },
      nativeSmokeWait: { wait: async (probe) => probe() },
      mobileOnboardingSmoke: { unfinished: async () => {} },
    },
  });
  assert.equal(calls.at(-1)[0], "mobile_smoke_finish");
  assert.equal(calls.at(-1)[1].failure, "migration");
  assert.ok(
    !calls.some(
      ([command]) =>
        command === "ai_create_conversation" ||
        command === "ai_conversation_action",
    ),
  );
});

test("the synthetic conversation uses a saved reference and starts its completion check after shell foreground", async () => {
  const calls = [];
  const waits = [];
  let foreground = false;
  const workspace = {
    id: "ios-documents:Native iOS fixture",
    name: "Native iOS fixture",
  };
  const invoke = async (command, args) => {
    calls.push([command, args]);
    if (command === "mobile_smoke_info")
      return {
        phase: "exercise",
        workspaceName: workspace.name,
        conversation: "fixture",
        shellWorker: true,
        textAttachment: "Attached text",
        referenceText: "Referenced text",
        imageBase64: "AA==",
      };
    if (command === "smoke_parent") return { id: "ios-documents:" };
    if (
      command === "smoke_create_fixture" ||
      command === "mobile_smoke_prepare" ||
      command === "mobile_smoke_finish"
    )
      return;
    if (command === "workspace_snapshot")
      return { ready: true, current: workspace };
    if (command === "ai_conversation_snapshot")
      return {
        taskActive: false,
        record: {
          draft: "written by A",
          messages: [{ content: "Retained synthetic message" }],
          runtime: {
            runs: [],
            pending: [{ text: "Retained queued input", state: "pending" }],
          },
        },
      };
    if (command === "ai_attachment_put") return { id: args.name };
    if (command === "files_request") {
      if (args.request.operation === "create") {
        assert.deepEqual(JSON.parse(JSON.stringify(args.request)), {
          workspaceId: workspace.id,
          operation: "create",
          path: "ios-reference.txt",
          text: "Referenced text",
        });
        return { status: "saved" };
      }
      assert.equal(args.request.operation, "captureReference");
      return { status: "ok", reference: { anchorRevision: "a".repeat(40) } };
    }
    if (
      command === "ai_create_conversation" ||
      command === "mobile_smoke_progress"
    )
      return;
    if (command === "ai_conversation_action") return { actionId: "admitted" };
    if (command === "ai_check_model_catalog") {
      assert.equal(args.scope, workspace.id);
      assert.equal(args.connectionId, "smoke-connection");
      return;
    }
    if (command === "ai_status")
      return {
        config: { connectionId: "smoke-connection" },
        available: true,
        selectedModel: "gpt-4.1-mini",
        catalog: { models: ["gpt-4o-mini", "gpt-4.1-mini"] },
      };
    if (command === "mobile_smoke_resumed") {
      assert.equal(args.transition, "shell");
      return foreground;
    }
    assert.fail("Unexpected fixture command");
  };
  const source = readFileSync(
    new URL("../app/src-tauri/tests/support/mobile-smoke.js", import.meta.url),
    "utf8",
  );
  await runInNewContext(source, {
    TextEncoder,
    atob,
    crypto: { randomUUID },
    document: {
      querySelector: (selector) => (selector === ".topic-window" ? {} : null),
    },
    window: {
      __TAURI_INTERNALS__: { invoke },
      nativeSmokeWait: {
        async wait(probe, message, { timeout }) {
          waits.push([message, timeout, foreground]);
          if (message === "shell-foreground") {
            assert.equal(await probe(), false);
            foreground = true;
          } else if (message === "native-terminal") {
            throw new DOMException(
              "Conversation not completed",
              "NativeSmokeTimeout",
            );
          }
          return probe();
        },
      },
      mobileOnboardingSmoke: { unfinished: async () => {} },
    },
  });
  assert.equal(
    calls.filter(([command]) => command === "ai_check_model_catalog").length,
    1,
  );
  assert.deepEqual(waits.slice(-2), [
    ["shell-foreground", 60000, false],
    ["native-terminal", 30000, true],
  ]);
  assert.equal(calls.at(-1)[1].failure, "native-terminal-timeout");
  assert.equal(
    calls.filter(([command]) => command === "files_request").length,
    2,
  );
});

test("an IPC-capable WebView without the application shell cannot qualify native presentation", async () => {
  const calls = [];
  const workspace = { id: "ios-documents:fixture", name: "Fixture" };
  const invoke = async (command, args) => {
    calls.push([command, args]);
    if (command === "mobile_smoke_info")
      return { phase: "exercise", workspaceName: workspace.name };
    if (command === "smoke_parent") return { id: "ios-documents:" };
    if (command === "workspace_snapshot")
      return { ready: true, current: workspace };
    if (command === "ai_conversation_snapshot")
      return {
        taskActive: false,
        record: {
          draft: "written by A",
          messages: [{ content: "Retained synthetic message" }],
          runtime: {
            runs: [],
            pending: [{ text: "Retained queued input", state: "pending" }],
          },
        },
      };
    if (
      [
        "smoke_create_fixture",
        "mobile_smoke_progress",
        "mobile_smoke_prepare",
        "mobile_smoke_finish",
      ].includes(command)
    )
      return;
    assert.fail("An unloaded application shell admitted work");
  };
  const source = readFileSync(
    new URL("../app/src-tauri/tests/support/mobile-smoke.js", import.meta.url),
    "utf8",
  );
  await runInNewContext(source, {
    document: { querySelector: () => null },
    window: {
      __TAURI_INTERNALS__: { invoke },
      nativeSmokeWait: {
        wait: async (probe) => {
          const value = await probe();
          if (!value) throw new Error("Shell is unavailable");
          return value;
        },
      },
      mobileOnboardingSmoke: { unfinished: async () => {} },
    },
  });
  assert.equal(calls.at(-1)[1].failure, "presentation");
  assert.ok(!calls.some(([command]) => command === "ai_create_conversation"));
});

test("failed native reports expose only allowlisted stages and retain fresh-run identity", async (t) => {
  const container = directory(t),
    runId = randomUUID();
  claimContainer(container, runId);
  for (const [stage, expected, cleanupError, expectedCleanupError] of [
    ...[
      "native-terminal-timeout",
      "native-result",
      "native-tools",
      "worker-platform-probe",
      "worker-sign-in",
      "worker-enter",
      "worker-outcome",
      "worker-idle",
    ].map((stage) => [stage, stage, null, null]),
    [
      "workspace-parent",
      "workspace-parent",
      "native.ai.secureStore.failed",
      "native.ai.secureStore.failed",
    ],
    [
      "/Users/PRIVATE/path?token=SECRET",
      "verification",
      "PRIVATE",
      "native.smoke.cleanupFailed",
    ],
  ]) {
    const calls = [];
    const apple = {
      async launchSmokeApp() {
        calls.push("launch");
        return 123;
      },
      async call(name) {
        calls.push(name);
      },
    };
    const provider = {
      url: "http://127.0.0.1:1234/v1/responses",
      token: "synthetic",
      async report(launchId) {
        return {
          passed: false,
          stage,
          ipcTrace: [
            {
              command: "workspace_action",
              operation: "close",
              status: "rejected",
              code: "PRIVATE",
              args: { token: "SECRET" },
            },
          ],
          runId,
          launchId,
          phase: "exercise",
          keysDeleted: false,
          cleanupError,
        };
      },
    };
    await assert.rejects(
      launchPhase(
        apple,
        provider,
        {
          container,
          runId,
          simulatorId: randomUUID(),
          supervisor: "a".repeat(64),
          phase: "exercise",
        },
        AbortSignal.timeout(1000),
      ),
      (error) => {
        assert.equal(error.code, "ios-native-report-failed");
        assert.deepEqual(error.nativeFailure, {
          stage: expected,
          ipcTrace: [
            {
              command: "workspace_action",
              operation: "close",
              status: "rejected",
              code: "unclassified",
            },
          ],
          cleanupError: expectedCleanupError,
          keysDeleted: false,
          phase: "exercise",
          runId,
        });
        assert.ok(!JSON.stringify(error.nativeFailure).includes("PRIVATE"));
        return true;
      },
    );
    assert.deepEqual(calls, ["launch", "stop_app_sim"]);
  }
  assert.equal(nativeFailureStage("worker-stop"), "worker-stop");
  assert.equal(
    nativeCleanupError("native.ai.secureStore.locked"),
    "native.ai.secureStore.locked",
  );
  assert.equal(
    nativeCleanupError("/Users/PRIVATE/path?token=SECRET"),
    "native.smoke.cleanupFailed",
  );
});

test("a missing app report identifies its launch phase without logging the cause", async (t) => {
  const container = directory(t);
  const runId = randomUUID();
  claimContainer(container, runId);
  const calls = [];
  const apple = {
    async launchSmokeApp() {
      calls.push("launch");
    },
    async call(name) {
      calls.push(name);
    },
  };
  const broker = {
    url: "http://127.0.0.1:1234/v1/responses",
    token: "synthetic-token",
    async report() {
      throw new DOMException("Private test path", "TimeoutError");
    },
  };
  await assert.rejects(
    launchPhase(
      apple,
      broker,
      {
        container,
        runId,
        simulatorId: randomUUID(),
        supervisor: "a".repeat(64),
        phase: "onboarding",
      },
      AbortSignal.timeout(1000),
    ),
    (error) => {
      assert.equal(error.code, "ios-native-report-unavailable");
      assert.deepEqual(error.nativeFailure, {
        phase: "onboarding",
        stage: "app-report",
        runId,
        timedOut: true,
      });
      return true;
    },
  );
  assert.deepEqual(calls, ["launch", "stop_app_sim"]);
});

test("an interrupted guided launch reports only its last recognized checkpoint", async (t) => {
  const container = directory(t);
  const runId = randomUUID();
  claimContainer(container, runId);
  const apple = {
    async launchSmokeApp(_simulator, environment) {
      const id = environment.SITUATE_NATIVE_IOS_LAUNCH_ID;
      writeFileSync(
        join(container, `.native-ios-smoke-progress-${id}`),
        JSON.stringify([
          ["onboarding-working-method", 1000],
          ["onboarding-draft", 2000],
          ["private content", 3000],
        ]),
      );
    },
    async call() {},
  };
  const provider = {
    async report() {
      throw new DOMException("Private path", "TimeoutError");
    },
  };
  await assert.rejects(
    launchPhase(
      apple,
      provider,
      {
        container,
        runId,
        simulatorId: randomUUID(),
        supervisor: "a".repeat(64),
        phase: "guided",
      },
      AbortSignal.timeout(1000),
    ),
    (error) => {
      assert.deepEqual(error.nativeFailure, {
        phase: "guided",
        stage: "app-report",
        runId,
        timedOut: true,
        appStage: "onboarding-draft",
      });
      return true;
    },
  );
});

test("a missing report retains the current app checkpoint and pending close IPC", async (t) => {
  const container = directory(t);
  const runId = randomUUID();
  claimContainer(container, runId);
  const timing = [];
  const previousLaunch = randomUUID();
  writeFileSync(
    join(container, `.native-ios-smoke-progress-${previousLaunch}`),
    JSON.stringify([["worker-stop", Date.UTC(2026, 0, 1)]]),
  );
  writeFileSync(
    join(container, `.native-ios-smoke-ipc-${previousLaunch}`),
    JSON.stringify([
      { command: "workspace_action", operation: "close", status: "completed" },
    ]),
  );
  let launchId;
  const apple = {
    async launchSmokeApp(_simulatorId, env) {
      launchId = env.SITUATE_NATIVE_IOS_LAUNCH_ID;
      return 123;
    },
    async call(name) {
      assert.equal(name, "stop_app_sim");
      throw Object.assign(new Error("Private tool output"), {
        code: "apple-tool-error",
      });
    },
  };
  const broker = {
    async report() {
      writeFileSync(
        join(container, `.native-ios-smoke-progress-${launchId}`),
        JSON.stringify([
          ["schedule-foreground", Date.UTC(2026, 0, 1, 0, 0, 1)],
          ["PRIVATE_STAGE", Date.UTC(2026, 0, 1)],
          ["workspace-close-drain", Date.UTC(2026, 0, 1, 0, 0, 2)],
          ["worker-stop", "PRIVATE_TIME"],
        ]),
      );
      writeFileSync(
        join(container, `.native-ios-smoke-ipc-${launchId}`),
        JSON.stringify([
          {
            command: "ai_conversations_abort",
            operation: "abort",
            status: "pending",
            scope: "PRIVATE_SCOPE",
          },
          { command: "PRIVATE_COMMAND", status: "pending" },
        ]),
      );
      throw new DOMException("Private test path", "TimeoutError");
    },
  };
  await assert.rejects(
    launchPhase(
      apple,
      broker,
      {
        container,
        runId,
        simulatorId: randomUUID(),
        phase: "exercise",
        onTiming: (event) => timing.push(event),
      },
      AbortSignal.timeout(1000),
    ),
    (error) => {
      assert.equal(error.code, "ios-native-report-unavailable");
      assert.deepEqual(error.nativeFailure, {
        phase: "exercise",
        stage: "app-report",
        appStage: "workspace-close-drain",
        ipcTrace: [
          {
            command: "ai_conversations_abort",
            operation: "abort",
            status: "pending",
            code: null,
          },
        ],
        stopFailed: true,
        runId,
        timedOut: true,
      });
      return true;
    },
  );
  assert.deepEqual(
    timing.filter(({ source }) => source === "app"),
    [
      {
        type: "ios-smoke-timing",
        source: "app",
        phase: "exercise",
        stage: "schedule-foreground",
        timestamp: "2026-01-01T00:00:01.000Z",
      },
      {
        type: "ios-smoke-timing",
        source: "app",
        phase: "exercise",
        stage: "workspace-close-drain",
        timestamp: "2026-01-01T00:00:02.000Z",
      },
    ],
  );
  assert.ok(
    timing.some(
      ({ stage, status }) => stage === "app-report" && status === "failed",
    ),
  );
  assert.equal(timing.at(-1).stage, "app-stop");
  assert.equal(timing.at(-1).status, "failed");
  assert.doesNotMatch(JSON.stringify(timing), /PRIVATE|synthetic-token/);
});

test("the background controller accepts only a future occurrence with a bounded following occurrence", (t) => {
  const marker = join(directory(t), "ios-schedule-background.json");
  const now = 1000000;
  const valid = { due: 1011000, followingDue: 1026000 };
  writeFileSync(marker, JSON.stringify(valid));
  assert.deepEqual(readBackgroundOccurrence(marker, now), valid);
  for (const invalid of [
    { due: now, followingDue: valid.followingDue },
    { due: 1090000, followingDue: 1105000 },
    { due: valid.due },
    { due: valid.due, followingDue: valid.due },
    { due: valid.due, followingDue: 1900000 },
  ]) {
    writeFileSync(marker, JSON.stringify(invalid));
    assert.throws(
      () => readBackgroundOccurrence(marker, now),
      /Invalid scheduled occurrence/,
    );
  }
});

test("an acknowledged Home action needs a fresh notification from this launch", async (t) => {
  const container = directory(t);
  const launchId = randomUUID();
  const marker = join(container, `.native-ios-smoke-background-${launchId}`);
  writeFileSync(marker, randomUUID());
  let presses = 0;
  const stages = [];
  await enterBackground(
    { container, launchId, apple: { pressHome: async () => ++presses } },
    "schedule",
    new AbortController().signal,
    (stage) => stages.push(stage),
    async () => {
      if (presses === 2) writeFileSync(marker, randomUUID());
    },
  );
  assert.deepEqual(stages, [
    "schedule-home",
    "schedule-wait-background",
    "schedule-home",
    "schedule-wait-background",
  ]);
});

test("when Home has no effect, switching to Settings still requires a fresh UIKit notification", async (t) => {
  const container = directory(t);
  const launchId = randomUUID();
  const marker = join(container, `.native-ios-smoke-background-${launchId}`);
  writeFileSync(marker, randomUUID());
  const simulatorId = randomUUID().toUpperCase();
  const signal = new AbortController().signal;
  const actions = [];
  let waited = 0;
  await enterBackground(
    {
      container,
      launchId,
      simulatorId,
      apple: { pressHome: async () => actions.push("home") },
      async execute(command, args, options) {
        assert.equal(command, "/usr/bin/xcrun");
        assert.deepEqual(args, [
          "simctl",
          "launch",
          simulatorId,
          "com.apple.Preferences",
        ]);
        assert.equal(options.signal, signal);
        assert.equal(options.capture, true);
        assert.ok(
          !Object.keys(options.env).some((key) =>
            key.startsWith("SIMCTL_CHILD_"),
          ),
        );
        actions.push("settings");
      },
    },
    "schedule",
    signal,
    () => {},
    async (ms) => {
      if (actions.at(-1) !== "settings") return;
      waited += ms;
      if (waited === 2500) writeFileSync(marker, randomUUID());
    },
  );
  assert.deepEqual(actions, ["home", "home", "settings"]);
  assert.equal(waited, 2500);
});

test("missing background notifications stop the transition after bounded retries", async (t) => {
  const container = directory(t);
  writeFileSync(
    join(container, `.native-ios-smoke-background-${randomUUID()}`),
    randomUUID(),
  );
  const actions = [];
  const stages = [];
  let waited = 0;
  await assert.rejects(
    enterBackground(
      {
        container,
        launchId: randomUUID(),
        simulatorId: randomUUID(),
        apple: { pressHome: async () => actions.push("home") },
        execute: async () => actions.push("settings"),
      },
      "shell",
      new AbortController().signal,
      (stage) => stages.push(stage),
      async (ms) => {
        waited += ms;
      },
    ),
    /did not confirm entering the background/,
  );
  assert.deepEqual(actions, ["home", "home", "settings"]);
  assert.deepEqual(stages.slice(-2), [
    "shell-settings",
    "shell-wait-background",
  ]);
  assert.equal(waited, 6000);
});

test("a slow Home action uses the first occurrence after backgrounding", () => {
  const occurrence = { due: 15000, followingDue: 30000 };
  assert.equal(firstBackgroundDue(occurrence, 14100), 15000);
  assert.equal(firstBackgroundDue(occurrence, 26000), 30000);
  assert.equal(firstBackgroundDue(occurrence, 30000), 45000);
});

test("a failed MCP Home action reports sanitized evidence without an app report", async (t) => {
  const container = directory(t);
  const mcp = await fakeApple(
    t,
    `const assert = require("node:assert/strict");
    require("node:readline").createInterface({ input: process.stdin }).on("line", (line) => {
      const { id, method, params } = JSON.parse(line);
      assert.equal(method, "tools/call");
      assert.ok(process.env.XCODEBUILDMCP_ENABLED_WORKFLOWS.split(",").includes("ui-automation"));
      assert.deepEqual(params, { name: "button", arguments: { buttonType: "home" } });
      console.log(JSON.stringify({ jsonrpc: "2.0", id, result: {
        isError: true,
        content: [{ type: "text", text: "Home press rejected by HID bridge at /Users/PRIVATE_NAME/socket" }]
      } }));
    });`,
  );
  const timing = [];
  const runId = randomUUID();
  claimContainer(container, runId);
  const root = join(container, "Documents", `Native iOS ${runId}`);
  mkdirSync(root, { recursive: true });
  writeFileSync(join(root, "ios-shell-timeout.txt"), "entered\n");
  const apple = {
    pressHome: mcp.pressHome.bind(mcp),
    async launchSmokeApp() {
      return 123;
    },
    async call(name) {
      assert.equal(name, "stop_app_sim");
    },
  };
  const fixture = {
    requests: 5,
    failure: null,
    shell: null,
    waitingForForeground: false,
  };
  const broker = {
    url: "http://127.0.0.1:1234/v1/responses",
    token: "synthetic-token",
    fixtureEvidence: () => fixture,
    report(_launch, signal) {
      return new Promise((_, reject) => {
        signal.addEventListener("abort", () => reject(signal.reason), {
          once: true,
        });
      });
    },
  };
  await assert.rejects(
    launchPhase(
      apple,
      broker,
      {
        container,
        runId,
        simulatorId: randomUUID(),
        supervisor: "a".repeat(64),
        phase: "exercise",
        shellWorker: true,
        onTiming: (event) => timing.push(event),
        async execute(command) {
          assert.fail(`Unexpected subprocess during Home action: ${command}`);
        },
      },
      AbortSignal.timeout(5000),
    ),
    (error) => {
      assert.equal(error.code, "ios-native-background-failed");
      const { transitions, elapsedMs, homeButton, ...failure } =
        error.nativeFailure;
      assert.ok(elapsedMs >= transitions.at(-1).elapsedMs);
      assert.deepEqual(failure, {
        phase: "exercise",
        stage: "shell-home",
        runId,
        timedOut: false,
        fixture,
      });
      assert.deepEqual(homeButton, {
        reason: "tool-error",
        tool: "button",
        exitCode: null,
        signal: null,
        spawnCode: null,
        bufferedCharacters: null,
        stderr: "Home press rejected by HID bridge at [path]",
      });
      const event = timing.find(
        ({ stage, status }) => stage === "shell-home" && status === "failed",
      );
      assert.deepEqual(event?.homeButton, homeButton);
      assert.doesNotMatch(
        JSON.stringify({ failure, homeButton, timing }),
        /PRIVATE/,
      );
      assert.deepEqual(
        transitions.map(({ stage }) => stage),
        ["shell-home"],
      );
      return true;
    },
  );
});

test("a direct smoke launch obtains the PID without a PTY or a second launch", async () => {
  const simulatorId = randomUUID().toUpperCase();
  const signal = AbortSignal.timeout(1000);
  const launch = AppleTools.prototype.launchSmokeApp.bind({
    environment: { PATH: "/usr/bin" },
  });
  const calls = [];
  const start = () =>
    launch(
      simulatorId,
      { SITUATE_NATIVE_IOS_RUN_ID: "synthetic" },
      signal,
      async (...args) => {
        calls.push(args);
        return `${BUNDLE}: 123`;
      },
    );
  assert.equal(await start(), 123);
  assert.deepEqual(calls, [
    [
      "/usr/bin/xcrun",
      ["simctl", "launch", "--terminate-running-process", simulatorId, BUNDLE],
      {
        env: {
          PATH: "/usr/bin",
          SIMCTL_CHILD_SITUATE_NATIVE_IOS_RUN_ID: "synthetic",
        },
        capture: true,
        signal,
      },
    ],
  ]);
  await assert.rejects(
    launch(simulatorId, {}, signal, async () => "unrelated.app: 123"),
    /no process identity/,
  );
});

test("launch orchestration addresses only the claimed smoke app and stops after verified report", async (t) => {
  const container = directory(t);
  const runId = randomUUID();
  const simulatorId = randomUUID();
  claimContainer(container, runId);
  const calls = [];
  const timing = [];
  let launched;
  const apple = {
    async launchSmokeApp(id, env) {
      calls.push(["launch", id]);
      launched = env;
    },
    async call(name, args) {
      calls.push([name, args]);
    },
  };
  const broker = {
    url: "http://127.0.0.1:1234/v1/responses",
    token: "synthetic-token",
    async report(launchId) {
      return {
        passed: true,
        runId,
        launchId,
        phase: "reopen",
        keysDeleted: true,
        deletedKeys: 1,
      };
    },
  };
  await launchPhase(
    apple,
    broker,
    {
      container,
      runId,
      simulatorId,
      supervisor: "a".repeat(64),
      phase: "reopen",
      onTiming: (event) => timing.push(event),
    },
    AbortSignal.timeout(1000),
  );
  assert.deepEqual(
    timing.map(({ phase, stage, status }) => `${phase}:${stage}:${status}`),
    [
      "reopen:app-launch:running",
      "reopen:app-launch:passed",
      "reopen:app-report:running",
      "reopen:app-report:passed",
      "reopen:app-stop:running",
      "reopen:app-stop:passed",
    ],
  );
  assert.ok(
    timing
      .filter(({ status }) => status === "passed")
      .every(({ durationMs }) => durationMs >= 0),
  );
  assert.deepEqual(calls, [
    ["launch", simulatorId],
    ["stop_app_sim", { bundleId: BUNDLE, simulatorId }],
  ]);
  assert.equal(launched.SITUATE_NATIVE_IOS_RUN_ID, runId);
  assert.equal(launched.SITUATE_NATIVE_IOS_PHASE, "reopen");
  assert.equal(launched.SITUATE_NATIVE_IOS_TOKEN, broker.token);
  assert.ok(!("HOME" in launched));
  writeFileSync(
    join(container, ".native-ios-smoke-owner"),
    JSON.stringify({ version: 1, runId: randomUUID() }),
  );
  await assert.rejects(
    launchPhase(
      apple,
      broker,
      { container, runId, phase: "reopen" },
      AbortSignal.timeout(1000),
    ),
    /ownership/,
  );
  assert.equal(calls.length, 2);
});
