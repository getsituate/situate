import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync, mkdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import {
  createPlan,
  planPaths,
  validateLaneInventory,
} from "./pipeline-plan.mjs";
import { imageInputs } from "./ci-image.mjs";
import { suiteAffectedFiles } from "./test-inputs.mjs";
import {
  createPlan as testPlan,
  parseOptions,
  sourceFiles,
  root,
  suiteInventory,
  runPlan,
} from "./test.mjs";

const suites = (plan) => plan.lanes.flatMap((lane) => lane.suites);
const isBackendSuite = (id) =>
  id.startsWith("backend-") || id === "sync-protocol";

test("developer-only inputs and required declarations do not activate app lanes", () => {
  for (const path of [
    "tools/dev-tui/src/app.rs",
    "tools/dev-tui/Cargo.lock",
    "tools/dev-tui/Cargo.toml",
    "tools/dev-tui/rust-toolchain.toml",
    "tools/dev.mjs",
    ".env.example",
    "tools/pipeline.mjs",
    "tools/pipeline-plan.mjs",
    "tools/release-notary-integration.test.mjs",
    "client/scripts/apple-release.test.mjs",
    ".pi/role-mode/roles/developer/SYSTEM.md",
    "docs/development/testing.md",
    "requirements/data/goals/GOAL-0001.md",
    "requirements/package-lock.json",
    "client/workshop/package-lock.json",
    "client/workshop/src-tauri/Cargo.lock",
    "client/scripts/ios-xcode.mjs",
  ]) {
    for (const mode of ["verify", "release"]) {
      const plan = planPaths([path, "changes/new.json"], { mode });
      assert.equal(plan.appImpact, false, path);
      assert.ok(
        plan.lanes.every(
          (lane) =>
            (lane.id === "browser" && lane.suites.every(isBackendSuite)) ||
            ![
              "frontend",
              "macos-code",
              "rust",
              "browser",
              "browser-webkit",
              "macos-native",
              "macos-compatibility",
            ].includes(lane.id),
        ),
        path,
      );
      assert.ok(suites(plan).includes("delivery-unit"));
      assert.ok(!suites(plan).includes("root-commits"));
      assert.ok(suites(plan).includes("root-history-secrets"));
      assert.ok(!suites(plan).includes("root-audit"));
      assert.equal(plan.reasons.length, 0, path);
    }
  }
  const tui = planPaths(["tools/dev-tui/Cargo.lock"]);
  assert.deepEqual(
    tui.lanes.find((lane) => lane.id === "tooling-macos").suites,
    ["dev-tui-macos"],
  );
});

test("screenshot review changes run the browser check in the tooling lane", () => {
  const plan = planPaths(["tools/screenshot-review/review.mjs"]);
  assert.equal(plan.appImpact, false);
  assert.ok(
    plan.lanes
      .find(({ id }) => id === "tooling")
      ?.suites.includes("runner-screenshot-review-browser"),
  );
  assert.ok(!plan.lanes.some(({ id }) => id === "browser"));
});

test("Verify selects the iOS Simulator for shared and iOS build inputs only", () => {
  for (const path of [
    ".github/workflows/verify.yml",
    "client/app/src/App.vue",
    "client/app/src-tauri/ios-project.yml.template",
    "client/app/src-tauri/tests/support/mobile-smoke.js",
    "client/app/src-tauri/dictation/Package.swift",
    "client/crates/situate-core/src/workspace_registry.rs",
    "client/crates/situate-host-macos/src/fs.rs",
    "client/crates/situate-host-macos/src/dictation.rs",
    "client/crates/tauri-plugin-workspace-access/ios/Sources/WorkspaceContent.swift",
    "client/packages/ui/package.json",
    "client/rust-toolchain.toml",
    "client/scripts/agent-e2e-fixture.mjs",
    "client/scripts/build-ios-shell-preview.sh",
    "client/scripts/ios-shell-worker-project.mjs",
    "client/scripts/native-ios-lease.mjs",
    "client/scripts/native-smoke-files.mjs",
    "client/scripts/plugin-api.mjs",
    "client/scripts/test-native-ios.mjs",
    "tools/ios-build-tools.sh",
    "tools/verify-ios-simulator.sh",
  ]) {
    assert.equal(planPaths([path]).iosSimulator, true, path);
    assert.equal(
      planPaths([path], { mode: "release" }).iosSimulator,
      undefined,
      path,
    );
  }
  assert.equal(planPaths([]).iosSimulator, false);
  for (const path of [
    ".github/workflows/release-macos.yml",
    "changes/ios-project-linking.json",
    "client/app/src-tauri/tauri.windows.conf.json",
    "client/app/tests/browser/layout.spec.ts",
    "client/crates/situate-host-macos/src/external.rs",
    "client/crates/tauri-plugin-workspace-access/android/build.gradle.kts",
    "client/workshop/src/App.vue",
    "docs/development/testing.md",
    "tools/release-qualification.mjs",
    "website/styles.css",
  ]) {
    assert.equal(planPaths([path]).iosSimulator, false, path);
  }
});

test("isolated frontend tests select their consumers, not desktop or simulator builds", () => {
  const cases = [
    ["client/app/src/save-text.test.ts", ["client-vue", "client-types"]],
    [
      "client/app/vitest.config.ts",
      ["client-vue", "client-types", "runner-unit"],
    ],
    [
      "client/app/src/test-setup.ts",
      ["client-vue", "client-types", "client-scripts-unit"],
    ],
    [
      "client/app/src/plugins/executor-boundary.test.ts",
      ["client-executor-integration", "client-types"],
    ],
    [
      "client/app/tests/browser/chat-scroll.spec.ts",
      [
        "client-browser-chromium",
        "client-browser-webkit-smoke",
        "client-visual",
        "client-scripts-unit",
        "client-types",
      ],
    ],
    [
      "client/app/tests/visual/baselines/mobile/chat-390x844-en-US.png",
      ["client-visual"],
    ],
  ];
  for (const [file, expected] of cases) {
    const plan = planPaths([file]);
    assert.equal(plan.appImpact, false, file);
    assert.equal(plan.iosSimulator, false, file);
    const ids = suites(plan);
    assert.ok(ids.includes("root-secrets") && ids.includes("root-format"));
    assert.deepEqual(
      ids.filter((id) => !id.startsWith("root-")).sort(),
      expected.toSorted(),
      file,
    );
    assert.equal(planPaths([file], { mode: "release" }).appImpact, false);
  }
  for (const file of [
    "client/app/tests/browser/auth-callback.spec.ts",
    "client/app/playwright.config.ts",
  ]) {
    const plan = planPaths([file]);
    assert.ok(suites(plan).includes("client-browser-msedge"));
    assert.ok(!suites(plan).includes("client-host"));
  }
  for (const file of [
    "client/app/src/save-text.ts",
    "client/app/src-tauri/tests/support/mobile-smoke.js",
    "client/app/src/App.vue",
  ]) {
    const mixed = planPaths([...cases.map(([path]) => path), file]);
    assert.equal(mixed.appImpact, true, file);
    assert.equal(mixed.iosSimulator, true, file);
    for (const id of suites(planPaths([file])))
      assert.ok(suites(mixed).includes(id), id);
  }
});

test("the simulator controller tests run in tooling without starting a simulator", () => {
  const file = "client/scripts/test-native-ios.test.mjs";
  const plan = planPaths([file]);
  assert.equal(plan.iosSimulator, false);
  assert.equal(plan.appImpact, false);
  const owners = testPlan({ platform: "linux" }).suites.filter((suite) =>
    suite.args.includes(file),
  );
  assert.deepEqual(
    owners.map(({ id }) => id),
    ["client-scripts-integration"],
  );
  assert.ok(suites(plan).includes(owners[0].id));
});

test("admin changes verify the portal and backend image without releasing a desktop app", () => {
  for (const file of [
    "client/admin/src/View.vue",
    "client/admin/src/brand/tokens.css",
    "client/admin/index.html",
  ]) {
    const plan = planPaths([file]);
    assert.equal(plan.appImpact, false, file);
    for (const id of [
      "admin-vue",
      "admin-types",
      "admin-build",
      "admin-browser",
      "backend-docker",
      "client-scripts-unit",
    ])
      assert.ok(suites(plan).includes(id), id);
    assert.ok(!suites(plan).includes("client-vue"));
  }
  for (const file of [
    "client/app/src/View.vue",
    "client/packages/ui/src/Button.vue",
    "design/brand/tokens.css",
  ])
    assert.ok(!suites(planPaths([file])).includes("backend-docker"));
});

test("sync input selects only service suites and shared policy", () => {
  for (const path of [
    "services/backend/src/main.rs",
    "services/backend/Cargo.toml",
    "services/backend/Cargo.lock",
    "services/backend/rust-toolchain.toml",
    "services/backend/Dockerfile",
    "services/backend/.dockerignore",
    "services/backend/docker-smoke.sh",
    "services/backend/compose.yaml",
    "services/backend/local-stack.sh",
    "services/backend/stack-common.sh",
    "services/backend/docker-command.py",
  ]) {
    const plan = planPaths([path]);
    assert.equal(plan.appImpact, false, path);
    assert.deepEqual(plan.reasons, [], path);
    const emailBuild = /\/(?:Cargo\.(?:toml|lock)|rust-toolchain\.toml)$/.test(
      path,
    );
    assert.deepEqual(
      plan.lanes.map(({ id }) => id),
      [
        "policy",
        "tooling",
        "docker-integration",
        ...(emailBuild ? ["browser"] : []),
      ],
      path,
    );
    assert.deepEqual(plan.lanes[1].suites, [
      "backend-format",
      "backend-clippy",
      "backend-test",
      ...(path.endsWith("/rust-toolchain.toml") ? ["sync-protocol"] : []),
    ]);
    assert.deepEqual(plan.lanes[2].suites, ["backend-docker"]);
    assert.equal(plan.lanes[2].execution, "host-docker");
    const release = planPaths([path], { mode: "release" });
    assert.equal(release.appImpact, false, path);
    assert.ok(!suites(release).some(isBackendSuite));
  }
});

test("PRs compare sync emails on renderer, preview, baseline and browser input changes", () => {
  for (const path of [
    "services/backend/src/account.rs",
    "services/backend/src/account/email.rs",
    "services/backend/src/account/email/message.html.in",
    "services/backend/src/account/email/header.png",
    "services/backend/src/mail.rs",
    "services/backend/src/hosted_accounts/smtp.rs",
    "services/backend/examples/preview_emails.rs",
    "services/backend/tests/visual/render.py",
    "services/backend/tests/visual/emails.spec.mjs",
    "services/backend/tests/visual/baselines/restart-320x800-dark.png",
    "client/package-lock.json",
    "tools/ci-image.lock.json",
  ]) {
    const plan = planPaths([path]);
    const browser = plan.lanes.find(({ id }) => id === "browser");
    assert.ok(browser?.suites.includes("backend-email-visual"), path);
    if (path.startsWith("services/backend/tests/visual/"))
      assert.deepEqual(
        suites(plan).filter(isBackendSuite),
        ["backend-email-visual"],
        path,
      );
    assert.ok(
      !suites(planPaths([path], { mode: "release" })).includes(
        "backend-email-visual",
      ),
      path,
    );
  }
  for (const path of [
    "client/app/src/App.vue",
    "services/backend/src/sync.rs",
    "website/styles.css",
  ])
    assert.ok(
      !suites(planPaths([path])).includes("backend-email-visual"),
      path,
    );
});

test("sync wire code is a shared service and native client build input", () => {
  const path = "services/backend/sync-protocol/src/unit.rs";
  const code = planPaths([path]);
  assert.equal(code.appImpact, true);
  for (const id of [
    "backend-format",
    "backend-clippy",
    "backend-test",
    "sync-protocol",
    "backend-docker",
    "client-host",
    "client-native",
    "client-windows-build",
  ]) {
    assert.ok(suites(code).includes(id), id);
    assert.deepEqual(suiteAffectedFiles(id, [path]), [path]);
  }
  assert.equal(planPaths([path], { mode: "release" }).appImpact, true);

  const vectors = planPaths([
    "services/backend/sync-protocol/tests/vectors/v1.txt",
  ]);
  assert.equal(vectors.appImpact, false);
  assert.deepEqual(
    vectors.lanes.map(({ id }) => id),
    ["policy", "tooling"],
  );
  assert.deepEqual(vectors.lanes[1].suites, ["sync-protocol"]);

  for (const name of [
    "log",
    "manifest",
    "recovery_wire",
    "recovery_admission",
  ]) {
    const embedded = `services/backend/sync-protocol/tests/vectors/${name}_v1.txt`;
    const fixture = planPaths([embedded]);
    assert.equal(fixture.appImpact, false);
    assert.deepEqual(suiteAffectedFiles("client-host", [embedded]), [embedded]);
    assert.ok(suites(fixture).includes("client-host"));
    assert.ok(suites(fixture).includes("sync-protocol"));
    assert.ok(!suites(fixture).includes("backend-docker"));
  }
});

test("sync preflight changes verify rollout evidence without building or releasing the app", () => {
  for (const file of [
    ".github/workflows/deploy-backend.yml",
    "infrastructure/backend/hosted_smoke.py",
    "infrastructure/backend/host/sync.caddy",
    "services/backend/src/catalog.sql",
  ]) {
    const plan = planPaths([file]);
    assert.ok(suites(plan).includes("backend-preflight"), file);
    assert.equal(plan.appImpact, false, file);
  }
  for (const file of [
    "infrastructure/production/blue-green/deliver.mjs",
    "infrastructure/production/blue-green/deliver.test.mjs",
  ]) {
    assert.ok(suites(planPaths([file])).includes("design-unit"), file);
  }
  const path = "infrastructure/backend/preflight.py";
  const plan = planPaths([path]);
  assert.equal(plan.appImpact, false);
  assert.deepEqual(
    plan.lanes.map(({ id }) => id),
    ["policy", "tooling"],
  );
  assert.deepEqual(plan.lanes[1].suites, ["backend-preflight"]);
  assert.ok(
    !suites(planPaths([path], { mode: "release" })).includes(
      "backend-preflight",
    ),
  );
});

test("tool image and container runtime inputs verify portable sync tools, not the service image", () => {
  const inputs = [
    ...imageInputs(root),
    "tools/ci-image.lock.json",
    "tools/ci-image.mjs",
    "tools/pipeline-container.mjs",
    "tools/pipeline-container.py",
    "tools/pipeline-container-entry.mjs",
    "tools/pipeline-environment.mjs",
  ];
  for (const id of [
    "backend-format",
    "backend-clippy",
    "backend-test",
    "sync-protocol",
    "backend-preflight",
    "backend-email-visual",
  ])
    assert.deepEqual(suiteAffectedFiles(id, inputs), inputs);
  assert.deepEqual(suiteAffectedFiles("backend-docker", inputs), [
    "package.json",
  ]);
  const plan = planPaths(["tools/ci-image.lock.json"]);
  assert.equal(plan.appImpact, false);
  assert.deepEqual(suites(plan).filter(isBackendSuite), [
    "backend-format",
    "backend-clippy",
    "backend-test",
    "sync-protocol",
    "backend-preflight",
    "backend-email-visual",
  ]);
});

test("Verify reruns sync suites when their runner or workflow changes", () => {
  for (const path of [
    "tools/test.mjs",
    "tools/test-inputs.mjs",
    "tools/test-scope.mjs",
    "tools/pipeline-plan.mjs",
    "tools/pipeline-setup.mjs",
    "tools/actions-adapter.mjs",
    "tools/pipeline-state.mjs",
    ".github/workflows/verify.yml",
  ]) {
    const plan = planPaths([path]);
    assert.deepEqual(
      suites(plan).filter(isBackendSuite),
      [
        "backend-format",
        "backend-clippy",
        "backend-test",
        "sync-protocol",
        "backend-preflight",
        "backend-docker",
        "backend-email-visual",
      ],
      path,
    );
  }
});

test("lane validation fails if a declared sync suite is absent or not supported", () => {
  const inventory = suiteInventory(sourceFiles(root), "darwin");
  for (const id of [
    "backend-format",
    "backend-clippy",
    "backend-test",
    "sync-protocol",
    "backend-preflight",
    "backend-docker",
    "backend-email-visual",
  ]) {
    assert.throws(
      () => validateLaneInventory(inventory.filter((suite) => suite.id !== id)),
      new RegExp(`Expected supported suite missing from inventory: ${id}`),
    );
  }
  assert.throws(
    () =>
      validateLaneInventory(
        inventory.map((suite) =>
          suite.id === "backend-test" ? { ...suite, kind: "coverage" } : suite,
        ),
      ),
    /Expected supported suite missing from inventory: backend-test/,
  );
  assert.throws(
    () =>
      validateLaneInventory([
        ...inventory,
        { id: "runner-fast", kind: "unit" },
      ]),
    /Missing lane assignment: runner-fast/,
  );
});

test("mixed sync and client changes preserve client verification and release selection", () => {
  const client = "client/app/src-tauri/src/lib.rs";
  const sync = "services/backend/src/main.rs";
  for (const mode of ["verify", "release"]) {
    const mixed = planPaths([sync, client], { mode });
    const standalone = planPaths([client], { mode });
    assert.equal(mixed.appImpact, true);
    assert.deepEqual(
      suites(mixed).filter((id) => !isBackendSuite(id)),
      suites(standalone),
    );
    assert.equal(suites(mixed).includes("backend-docker"), mode === "verify");
  }
});

test("large mixed changes bound path explanations without hiding affected suites", () => {
  const sources = Array.from(
    { length: 1_100 },
    (_, index) => `client/crates/situate-core/src/module_${index}.rs`,
  );
  const other = Array.from(
    { length: 1_100 },
    (_, index) => `unclassified/input_${index}.bin`,
  );
  const late = "website/styles.css";
  const plan = planPaths([...sources, ...other, late]);
  const small = planPaths([sources[0], other[0], late]);
  assert.deepEqual(suites(plan), suites(small));
  assert.equal(plan.appImpact, true);
  assert.equal(plan.iosSimulator, small.iosSimulator);
  assert.ok(
    plan.reasons.some((reason) => reason.includes("more unclassified inputs")),
  );
  const rust = plan.lanes.find(({ id }) => id === "rust");
  assert.ok(rust.reasons.includes(`Input changed: ${sources[0]}`));
  assert.ok(
    rust.reasons.some((reason) => reason.includes("more changed inputs")),
  );
  assert.ok(Buffer.byteLength(JSON.stringify(plan)) < 128 * 1024);
});

test("large visual updates keep the Actions plan small without changing suite selection", () => {
  const snapshots = Array.from(
    { length: 1_000 },
    (_, i) =>
      `client/app/tests/visual/baselines/${i % 2 ? "mobile" : "desktop"}/chat.conversations.fixture-${i}-1280x800-en-US.png`,
  );
  const source = "client/app/src/App.vue";
  const plan = planPaths([source, ...snapshots]);
  assert.deepEqual(
    suites(plan),
    suites(planPaths([source, ...snapshots.slice(0, 2)])),
  );
  const reasons = plan.lanes.find(({ id }) => id === "browser").reasons;
  assert.ok(reasons.includes(`Input changed: ${source}`));
  assert.ok(
    reasons.includes(
      "Inputs changed: 500 visual baselines in client/app/tests/visual/baselines/desktop/",
    ),
  );
  assert.ok(
    reasons.includes(
      "Inputs changed: 500 visual baselines in client/app/tests/visual/baselines/mobile/",
    ),
  );
  assert.ok(Buffer.byteLength(JSON.stringify(plan)) < 128 * 1024);
});

test("public website inputs require browser verification without triggering an app release", () => {
  for (const path of [
    "website/styles.css",
    ".github/workflows/deploy-website.yml",
  ]) {
    for (const mode of ["verify", "release"]) {
      const plan = planPaths([path], { mode });
      assert.equal(plan.appImpact, false, path);
      assert.deepEqual(
        plan.lanes.find((lane) => lane.id === "browser")?.suites,
        ["design-website-browser"],
        path,
      );
      assert.ok(!plan.lanes.some((lane) => lane.id === "browser-webkit"));
    }
  }
  assert.ok(
    suites(planPaths(["design/brand/tokens.css"])).includes(
      "design-website-browser",
    ),
  );
  const app = planPaths(["client/app/src/App.vue"], { mode: "release" });
  assert.ok(!suites(app).includes("design-website-browser"));
});

test("PRs compare app screenshots when visual inputs change", () => {
  for (const path of [
    "client/app/src/App.vue",
    "client/packages/ui/src/SituateButton.vue",
    "client/packages/localization/src/catalogs/de.ui.json",
    "client/app/tests/browser/settings.spec.ts",
    "client/app/tests/visual/baselines/mobile/settings.categories-320x900-de-DE.png",
    "client/app/playwright.visual.config.ts",
    "tools/ci-image.lock.json",
    "tools/visual-tests.mjs",
    ".github/workflows/verify.yml",
  ]) {
    const browser = planPaths([path]).lanes.find(({ id }) => id === "browser");
    assert.ok(browser?.suites.includes("client-visual"), path);
    assert.equal(browser.timeoutSeconds, 3600, path);
    assert.ok(
      !suites(planPaths([path], { mode: "release" })).includes("client-visual"),
      path,
    );
  }
  for (const path of [
    "website/styles.css",
    "docs/development/testing.md",
    "client/crates/situate-core/src/lib.rs",
  ])
    assert.ok(!suites(planPaths([path])).includes("client-visual"), path);
});

test("guide changes select their build and delivery consumers independently of app release", () => {
  for (const [path, app, contract, product, website] of [
    [
      "client/app/src/user-guide/content/articles/import.adoc",
      false,
      true,
      true,
      true,
    ],
    [
      "client/app/src/user-guide/content/de/import.adoc",
      false,
      true,
      true,
      true,
    ],
    ["client/app/src/user-guide/content/catalog.json", false, true, true, true],
    ["client/packages/localization/locales.json", true, true, true, false],
    ["docs/user-manual/README.md", false, false, false, false],
    ["website/guides/render.mjs", false, false, false, true],
    ["client/app/src/guide/GuideReader.vue", true, false, true, false],
    [
      "client/workshop/src/guide/PrototypeReader.vue",
      false,
      false,
      false,
      false,
    ],
    ["client/scripts/user-guide.mjs", true, true, true, true],
    ["client/scripts/user-guide-vite.mjs", true, true, true, false],
  ]) {
    const verify = planPaths([path]);
    const release = planPaths([path], { mode: "release" });
    assert.equal(verify.appImpact, app, path);
    assert.equal(release.appImpact, app, path);
    assert.equal(verify.reasons.length, 0, path);
    const frontend = verify.lanes.find(({ id }) => id === "frontend");
    const browser = verify.lanes.find(({ id }) => id === "browser");
    assert.equal(
      frontend?.suites.includes("client-user-guide") ?? false,
      contract,
      path,
    );
    assert.equal(
      browser?.suites.includes("client-browser-chromium") ?? false,
      product,
      path,
    );
    assert.equal(
      browser?.suites.includes("design-website-browser") ?? false,
      website,
      path,
    );
    assert.equal(
      browser?.suites.includes("client-visual") ?? false,
      product,
      path,
    );
    if (!app)
      assert.deepEqual(
        suites(release),
        suites(verify).filter((id) => id !== "client-visual"),
        path,
      );
  }
});

test("app consumers and native harnesses have explicit host assignments", () => {
  const frontend = planPaths(["client/app/src/App.vue"]);
  assert.equal(frontend.appImpact, true);
  assert.ok(suites(frontend).includes("client-vue"));
  assert.ok(
    frontend.lanes
      .find((lane) => lane.id === "frontend")
      .suites.includes("client-architecture"),
  );
  assert.equal(
    frontend.lanes.find((lane) => lane.id === "browser").host,
    "linux",
  );
  assert.equal(
    frontend.lanes.find((lane) => lane.id === "frontend").host,
    "linux",
  );
  const harness = planPaths(["tools/native-vm.mjs"]);
  assert.equal(harness.appImpact, true);
  assert.ok(suites(harness).includes("client-native"));
  assert.ok(!suites(harness).includes("client-vue"));
  const unknown = planPaths(["unclassified/runtime.bin"]);
  assert.equal(unknown.appImpact, true);
  assert.match(unknown.reasons[0], /Conservative/);
});

test("app PRs cover both Intel checks and all native suites required on main", () => {
  const selected = (path, mode) =>
    planPaths([path], { mode }).lanes.find(
      ({ id }) => id === "macos-compatibility",
    )?.suites;
  for (const path of [
    "client/app/src/App.vue",
    "client/scripts/apple-release.mjs",
    "tools/native-vm.mjs",
  ]) {
    const native = (mode) =>
      planPaths([path], { mode })
        .lanes.filter(({ host }) => host === "macos")
        .map(({ id, suites, timeoutSeconds }) => ({
          id,
          suites,
          timeoutSeconds,
        }));
    assert.deepEqual(native("verify"), native("release"), path);
  }
  assert.deepEqual(
    selected("client/app/src-tauri/src/dictation.rs", "verify"),
    ["client-native-compatibility", "client-dictation-recognition"],
  );
  assert.deepEqual(selected("client/app/src/App.vue", "release"), [
    "client-native-compatibility",
    "client-dictation-recognition",
  ]);
});

test("Intel macOS compatibility allows 45 minutes per suite in PR and release verification", () => {
  for (const mode of ["verify", "release"]) {
    const lane = planPaths(["client/app/src/App.vue"], { mode }).lanes.find(
      ({ id }) => id === "macos-compatibility",
    );
    assert.equal(lane.timeoutSeconds, 2700, mode);
  }
});

test("Windows checks are selected together for product and Windows CI inputs", () => {
  const lane = (path, mode) =>
    planPaths([path], { mode }).lanes.find(({ id }) => id === "windows-native");
  const ids = ["client-windows-build", "client-windows-workspace"];
  for (const path of [
    "client/app/src/App.vue",
    "client/Cargo.lock",
    "client/scripts/ai-catalog.mjs",
    "client/scripts/ui-boundary.mjs",
    "client/scripts/localization-check.mjs",
    "tools/test-windows.mjs",
    "tools/test-windows.test.mjs",
    "tools/test-windows-cargo.ps1",
    "tools/test-windows-sync.ps1",
    "tools/windows-vm-smoke.ps1",
    ".github/workflows/verify.yml",
    "tools/pipeline-bootstrap.py",
    "package.json",
  ]) {
    const selected = lane(path, "verify");
    assert.deepEqual(selected?.suites, ids, path);
    assert.equal(selected.host, "windows");
    assert.equal(selected.execution, "native");
  }
  for (const path of [
    "docs/development/testing.md",
    "client/workshop/src/App.vue",
    "changes/new.json",
    "client/scripts/final-artifact-qualification.mjs",
    "client/scripts/final-artifact-qualification.test.mjs",
    "client/scripts/apple-release.mjs",
    "client/scripts/native-smoke-runtime.mjs",
    "tools/native-vm.mjs",
  ])
    assert.equal(lane(path, "verify"), undefined, path);
  assert.equal(lane("client/app/src/App.vue", "release"), undefined);
  assert.ok(
    planPaths(["tools/native-vm.mjs"]).lanes.some(
      ({ id }) => id === "macos-native",
    ),
  );
  assert.ok(
    suites(
      planPaths(["client/scripts/final-artifact-qualification.mjs"]),
    ).includes("client-scripts-unit"),
  );
});

test("editing the external sign-in page selects Edge on macOS", () => {
  const edgeLane = (path) =>
    planPaths([path], { mode: "verify" }).lanes.find(({ suites }) =>
      suites.includes("client-browser-msedge"),
    );
  const lane = edgeLane("client/app/tests/browser/auth-callback.spec.ts");
  assert.equal(lane?.id, "macos-code");
  assert.equal(lane.host, "macos");
  assert.equal(edgeLane("client/app/src/App.vue").id, "macos-code");
});

test("release-only browser selection still runs both product engines", () => {
  const paths = ["tools/native-vm.mjs"];
  const browserJobs = (mode) =>
    planPaths(paths, { mode }).lanes.filter(({ id }) =>
      id.startsWith("browser"),
    );
  assert.deepEqual(browserJobs("verify"), []);
  assert.deepEqual(
    browserJobs("release").map(({ id, suites }) => [id, suites]),
    [
      ["browser", ["client-executor-integration", "client-browser-chromium"]],
      ["browser-webkit", ["client-browser-webkit-smoke"]],
    ],
  );
});

test("verify runs the SDK reference check for an isolated generator change", () => {
  const plan = planPaths(["client/scripts/plugin-api.mjs"], { mode: "verify" });
  const frontend = plan.lanes.find(({ id }) => id === "frontend");
  assert.ok(frontend?.suites.includes("client-plugin-sdk-reference"));
});

test("release source gates are complete, unique and exclude diagnostics and advisory scans", () => {
  const plan = planPaths(["client/app/src/App.vue"], { mode: "release" });
  const ids = suites(plan);
  assert.equal(ids.length, new Set(ids).size);
  for (const id of [
    "client-browser-chromium",
    "client-browser-webkit-smoke",
    "client-browser-msedge",
    "client-native",
    "client-agent-e2e",
    "client-migrations",
    "root-rust",
    "root-secrets",
    "client-types",
    "client-architecture",
    "client-plugin-sdk-reference",
  ])
    assert.ok(ids.includes(id), id);
  for (const id of [
    "root-audit",
    "root-kotlin",
    "client-visual",
    "workshop-vue",
    "client-scripts-platform",
    "runner-platform",
    "dev-tui-unit",
    "requirements-build",
    "requirements-browser",
    "pi-unit",
  ])
    assert.ok(!ids.includes(id), id);
  for (const lane of plan.lanes) {
    const execution = testPlan({
      suite: lane.suites,
      platform: { macos: "darwin", linux: "linux", windows: "win32" }[
        lane.host
      ],
    });
    assert.deepEqual(
      execution.suites.map((suite) => suite.id).sort(),
      [...lane.suites].sort(),
    );
  }
});

test("explicit execution rejects missing hosts and IDs and preserves historical reports", async () => {
  assert.deepEqual(
    parseOptions(["--suite", "client-vue", "--suite", "root-secrets"]).suite,
    ["client-vue", "root-secrets"],
  );
  assert.throws(() => testPlan({ suite: ["unknown"] }), /Unknown suite/);
  assert.throws(
    () => testPlan({ suite: ["client-native"], platform: "linux" }),
    /macOS host/,
  );
  assert.equal(testPlan().scope, "supported");
  const legacy = await runPlan({ scope: "mvp", profile: "mvp", suites: [] });
  assert.equal(legacy.scope, "mvp");
  assert.equal(legacy.profile, "mvp");
  assert.throws(
    () => testPlan({ suite: ["client-vue"], unit: true }),
    /cannot be combined/,
  );
});

test("delivery contracts have one owner and explicit consumer rules", () => {
  const additions = [
    "tools/pipeline.test.mjs",
    "tools/github-release.test.mjs",
    "infrastructure/releases/allocator.test.mjs",
    "infrastructure/releases/recovery.test.mjs",
  ];
  const inventory = suiteInventory(
    [...new Set([...sourceFiles(root), ...additions])],
    "darwin",
  );
  for (const path of additions)
    assert.deepEqual(
      inventory
        .filter((suite) => suite.covers.includes(path))
        .map((suite) => suite.id),
      ["delivery-unit"],
    );
  assert.ok(
    suites(planPaths(["infrastructure/releases/github.mjs"])).includes(
      "delivery-unit",
    ),
  );
  const plan = planPaths(["tools/pipeline.mjs"]);
  assert.ok(suites(plan).includes("delivery-unit"));
  assert.ok(!suites(plan).includes("runner-unit"));
  assert.ok(!suites(planPaths(["tools/dev.mjs"])).includes("delivery-unit"));
});

test("migration delivery contracts have one owner and follow release and native consumers", () => {
  const files = [
    "tools/migration-history.test.mjs",
    "tools/published-migrations.test.mjs",
  ];
  const inventory = suiteInventory(sourceFiles(root), "darwin");
  for (const path of files)
    assert.deepEqual(
      inventory
        .filter((suite) => suite.covers.includes(path))
        .map((suite) => suite.id),
      ["delivery-migrations"],
    );
  const execution = testPlan({
    suite: ["delivery-migrations"],
    platform: "linux",
  });
  assert.deepEqual(execution.suites[0].args, [
    "--test",
    "--test-concurrency=1",
    ...files,
  ]);
  for (const path of [
    "tools/migration-history.mjs",
    "tools/published-migrations.mjs",
    "tools/release-inputs.mjs",
    "client/scripts/apple-release.mjs",
    "client/crates/situate-migrations/src/registry.rs",
    "client/Cargo.lock",
    "releases/migration-checkpoint.json",
    "infrastructure/releases/transport.mjs",
  ])
    assert.ok(suites(planPaths([path])).includes("delivery-migrations"), path);
  for (const path of [
    "tools/dev.mjs",
    "tools/dev-tui/Cargo.lock",
    "docs/development/testing.md",
    "changes/new.json",
    "client/app/src/App.vue",
  ])
    assert.ok(!suites(planPaths([path])).includes("delivery-migrations"), path);
  assert.ok(
    !suites(planPaths(["tools/migration-history.mjs"])).includes("runner-unit"),
  );
  assert.equal(
    planPaths(["tools/migration-history.mjs"]).lanes.find((lane) =>
      lane.suites.includes("delivery-migrations"),
    ).id,
    "tooling",
  );
});

test("platform-only Node fixtures have independent optional discovery", () => {
  const inventory = suiteInventory(
    [
      ...new Set([
        ...sourceFiles(root),
        "tools/bootstrap-mobile.test.mjs",
        "client/scripts/ios-xcode.test.mjs",
        "client/scripts/ios-xcode.integration.test.mjs",
      ]),
    ],
    "darwin",
  );
  for (const [file, owner] of [
    ["tools/bootstrap-mobile.test.mjs", "runner-platform"],
    ["client/scripts/ios-xcode.test.mjs", "client-scripts-platform"],
    ["client/scripts/native-ios-lease.test.mjs", "client-scripts-platform"],
    [
      "client/scripts/ios-xcode.integration.test.mjs",
      "client-scripts-platform-integration",
    ],
  ]) {
    assert.deepEqual(
      inventory
        .filter((suite) => suite.covers.includes(file))
        .map((suite) => suite.id),
      [owner],
    );
    assert.ok(!testPlan().suites.some((suite) => suite.id === owner));
  }
});

function repository(t) {
  const directory = mkdtempSync(join(tmpdir(), "pipeline-plan-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const git = (...args) =>
    execFileSync("git", args, {
      cwd: directory,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    }).trim();
  git("init", "-b", "main");
  git("config", "user.name", "Fixture");
  git("config", "user.email", "fixture@example.invalid");
  // The registry checks test discovery without reading test contents.
  for (const path of sourceFiles(root).filter(
    (path) =>
      /\.(test|spec)\.[cm]?[jt]sx?$/.test(path) ||
      path === "tools/screenshot-review/review.browser.mjs",
  )) {
    mkdirSync(dirname(join(directory, path)), { recursive: true });
    writeFileSync(join(directory, path), "");
  }
  const commit = () => {
    git("add", ".");
    git("commit", "-qm", "test: fixture");
    return git("rev-parse", "HEAD");
  };
  return {
    directory,
    git,
    commit,
    write(path) {
      mkdirSync(dirname(join(directory, path)), { recursive: true });
      writeFileSync(join(directory, path), "fixture\n");
    },
  };
}

test("exact source planning includes rename/deletion and ignores dirty checkout inputs", async (t) => {
  const repo = repository(t);
  repo.write("client/app/src/old.vue");
  const base = repo.commit();
  repo.git("mv", "client/app/src/old.vue", "tools/moved.vue");
  const source = repo.commit();
  repo.write("unclassified-dirty.bin");
  const plan = await createPlan({ root: repo.directory, source, base });
  assert.equal(plan.schemaVersion, 1);
  assert.equal(plan.source, source);
  assert.equal(plan.base, base);
  assert.equal(plan.appImpact, true);
  assert.equal(plan.iosSimulator, true);
  assert.ok(
    plan.lanes
      .flatMap((lane) => lane.reasons)
      .some((reason) => reason.includes("client/app/src/old.vue")),
  );
  assert.ok(!JSON.stringify(plan).includes("unclassified-dirty.bin"));
  await assert.rejects(
    createPlan({ root: repo.directory, source: "HEAD", base }),
    /exact full commit SHA/,
  );
  await assert.rejects(
    createPlan({ root: repo.directory, source, base: "f".repeat(40) }),
  );
  await assert.rejects(
    createPlan({ root: repo.directory, source, base, changedPaths: [] }),
    /do not match/,
  );
});

test("deleting the sync crate does not skip its required lane checks", async (t) => {
  const repo = repository(t);
  repo.write("services/backend/Cargo.toml");
  const base = repo.commit();
  repo.git("rm", "services/backend/Cargo.toml");
  const source = repo.commit();
  const plan = await createPlan({ root: repo.directory, source, base });
  assert.equal(plan.appImpact, false);
  assert.ok(suites(plan).includes("backend-test"));
  assert.ok(suites(plan).includes("backend-docker"));
});

test("release impact accumulates undelivered changes across tool-only commits", async (t) => {
  const repo = repository(t);
  const completedSource = repo.commit();
  repo.write("client/app/src/new.vue");
  const base = repo.commit();
  repo.write("tools/launcher.mjs");
  const source = repo.commit();
  assert.equal(
    (await createPlan({ root: repo.directory, source, base })).appImpact,
    false,
  );
  const plan = await createPlan({
    root: repo.directory,
    source,
    base,
    completedSource,
    mode: "release",
  });
  assert.equal(plan.appImpact, true);
  assert.ok(suites(plan).includes("client-native"));
  await assert.rejects(
    createPlan({ root: repo.directory, source, base, mode: "release" }),
    /completedSource/,
  );
  repo.git("checkout", "-b", "diverged", completedSource);
  repo.write("tools/diverged.mjs");
  const unrelated = repo.commit();
  await assert.rejects(
    createPlan({
      root: repo.directory,
      source,
      base,
      completedSource: unrelated,
      mode: "release",
    }),
  );
  const branchPlan = await createPlan({
    root: repo.directory,
    source,
    base: unrelated,
  });
  assert.equal(branchPlan.appImpact, true);
});

test("shallow history cannot become an empty successful plan", async (t) => {
  const repo = repository(t);
  const source = repo.commit();
  writeFileSync(join(repo.directory, ".git", "shallow"), `${source}\n`);
  await assert.rejects(
    createPlan({ root: repo.directory, source, base: source }),
    /complete Git history/,
  );
});
