import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { laneHosts } from "./actions-adapter.mjs";

const read = (name) =>
  readFileSync(
    new URL(`../.github/workflows/${name}.yml`, import.meta.url),
    "utf8",
  );
const pipelineWorkflows = [
  "verify",
  "deploy-website",
  "deploy-architecture",
  "release-macos",
  "publish-macos",
  "dependency-monitoring",
  "diagnostics",
  "verify-hosting",
  "deploy-hosting",
  "sonarcloud",
];
function job(workflow, id) {
  const body = workflow.match(
    new RegExp(`\\n  ${id}:\\n([\\s\\S]*?)(?=\\n  [a-z][a-z0-9-]*:|$)`),
  )?.[1];
  assert.ok(body, `Missing job ${id}`);
  return body;
}

test("Verify requires the iOS simulator smoke when iOS build inputs change", () => {
  const verify = read("verify");
  const shared = job(verify, "macos-arm64");
  const ios = shared
    .split("      - id: ios-simulator\n")[1]
    ?.split(/^ {6}- /m)[0];
  assert.ok(ios);
  assert.match(
    shared,
    /- id: macos-code\n[\s\S]*- id: macos-native\n[\s\S]*- id: ios-simulator\n/,
  );
  assert.doesNotMatch(verify, /^ {2}ios-simulator:/m);
  assert.match(
    job(verify, "plan"),
    /ios_simulator: \$\{\{ steps\.plan\.outputs\.ios_simulator \}\}/,
  );
  assert.match(
    shared.split("    steps:")[0],
    /needs\.plan\.outputs\.ios_simulator == 'true'/,
  );
  assert.match(
    shared,
    /runs-on: .*ios_simulator == 'true' && 'xcode-27' \|\| 'macos-latest'/,
  );
  assert.match(
    ios,
    /steps\.bootstrap\.outcome == 'success' && needs\.plan\.outputs\.ios_simulator == 'true'/,
  );
  assert.match(
    ios,
    /DEVELOPER_DIR: \/Applications\/Xcode_27\.2\.app\/Contents\/Developer/,
  );
  assert.match(
    shared,
    /ios-simulator-result: \$\{\{ steps\.ios-simulator\.outcome \}\}/,
  );
  assert.match(ios, /name: iOS Simulator smoke\n/);
  assert.match(ios, /run: bash tools\/verify-ios-simulator\.sh/);
  assert.doesNotMatch(
    ios,
    /continue-on-error|secrets\.|environment:|actions\/upload-|contents: write/,
  );
});

test("the simulator gate runs the requested journeys and fails if the Duo is missing or fails", (t) => {
  if (spawnSync("jq", ["--version"]).error?.code === "ENOENT")
    return t.skip("jq is not installed");
  const dir = mkdtempSync(join(tmpdir(), "ios-gate-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const script = join(dir, "verify-ios-simulator.sh");
  writeFileSync(
    script,
    readFileSync(new URL("./verify-ios-simulator.sh", import.meta.url)),
  );
  writeFileSync(
    join(dir, "ios-build-tools.sh"),
    `
ios_tools=$PWD
ios_toolchain=test
VOLTA_HOME=$PWD
xcodebuildmcp() { echo "$INVENTORY"; }
xcrun() { echo "$@" >> calls; return "$SHUTDOWN_STATUS"; }
fetch_ios_tool() { : > "$2"; }
rustup() { :; }
node() {
  case "$1" in
    tools/npm-ci.mjs) ;;
    tools/run-coordinated.mjs) echo kit ;;
    client/scripts/test-native-ios.mjs)
      if [[ $RUNNER_ENVIRONMENT == github-hosted ]]; then
        [[ $SITUATE_IOS_FRONTEND_RECEIPT == "$ios_tools/frontend.sha256" ]] || return 8
      else
        [[ -z \${SITUATE_IOS_FRONTEND_RECEIPT:-} ]] || return 8
      fi
      echo "$@" >> calls
      if [[ "$*" == *--duo* ]]; then
        command -v duoctl >/dev/null
        return "$DUO_STATUS"
      fi ;;
    *) exit 2 ;;
  esac
}
`,
  );
  const ipad = {
    name: "iPad (A16)",
    runtime: "iOS 27.2",
    simulatorId: "ipad",
    isAvailable: true,
    state: "Shutdown",
  };
  const duo = {
    ...ipad,
    name: "iPhone Duo",
    simulatorId: "duo",
    runtime: "iOS 27.2.iPhone19.4",
  };
  function run(simulators, status = 0, shutdown = 0, runner = "github-hosted") {
    return spawnSync("bash", [script], {
      cwd: dir,
      encoding: "utf8",
      env: {
        PATH: process.env.PATH,
        GITHUB_ACTIONS: "true",
        RUNNER_ENVIRONMENT: runner,
        GITHUB_WORKSPACE: dir,
        INVENTORY: JSON.stringify({ didError: false, data: { simulators } }),
        DUO_STATUS: String(status),
        SHUTDOWN_STATUS: String(shutdown),
      },
    });
  }
  const target = join(dir, "client", "target");
  const desktop = ["debug", "native-smoke"].map((name) => join(target, name));
  const ios = join(target, "ios-xcode");
  for (const path of [...desktop, ios]) mkdirSync(path, { recursive: true });
  const verify = run([ipad, duo]);
  assert.equal(verify.status, 0, verify.stderr);
  for (const path of desktop) assert.equal(existsSync(path), false);
  assert.ok(existsSync(ios));
  const calls = () =>
    readFileSync(join(dir, "calls"), "utf8").trim().split("\n");
  assert.equal(calls().length, 3);
  assert.match(
    calls()[0],
    /--simulator-id ipad --shell-kit kit --shell-worker/,
  );
  assert.equal(calls()[1], "simctl shutdown ipad");
  assert.match(calls()[2], /--simulator-id duo --duo/);
  for (const path of desktop) mkdirSync(path);
  assert.equal(run([ipad, duo], 0, 9, "self-hosted").status, 9);
  for (const path of desktop) assert.ok(existsSync(path));
  assert.equal(calls().at(-1), "simctl shutdown ipad");
  assert.equal(run([ipad, duo], 7).status, 7);
  for (const inventory of [[ipad], [duo, duo], [{ ...duo, state: "Booted" }]]) {
    const rejected = run(inventory);
    assert.notEqual(rejected.status, 0);
    assert.match(
      rejected.stderr,
      /Expected one available, shut-down iPhone Duo/,
    );
  }
});

test("every desktop release also builds and uploads the iOS beta on the existing ARM64 runner", () => {
  const verify = read("verify");
  const cd = read("release-macos");
  const create = job(cd, "create");
  const [header] = create.split("    steps: &creator-steps\n");
  assert.match(header, /runs-on: xcode-27\n/);
  assert.match(
    header,
    /DEVELOPER_DIR: \/Applications\/Xcode_27\.2\.app\/Contents\/Developer/,
  );
  assert.equal(cd.match(/run: bash tools\/build-ios-release\.sh/g)?.length, 1);
  assert.doesNotMatch(cd, /SITUATE_IOS_BETA_\w+_ENABLED|ios-beta-unsigned/);
  assert.match(
    create,
    /id: github_release[\s\S]*?id: ios-build[\s\S]*?id: ios-upload/,
  );
  const build = create
    .split("      - id: ios-build\n")[1]
    .split("      - id: ios-upload\n")[0];
  const upload = create
    .split("      - id: ios-upload\n")[1]
    .split("      - name: Save TestFlight upload receipt")[0];
  assert.match(build, /secrets\.APPLE_IOS_DISTRIBUTION_P12_BASE64/);
  assert.match(
    build,
    /SITUATE_SYNC_SERVICE_NAMESPACE: \$\{\{ vars\.SITUATE_SYNC_SERVICE_NAMESPACE \}\}/,
  );
  assert.doesNotMatch(upload, /SITUATE_SYNC_SERVICE_NAMESPACE/);
  assert.doesNotMatch(build, /secrets\.APPLE_API_/);
  assert.doesNotMatch(build + upload, /^ {8}(?:if|continue-on-error):/m);
  assert.doesNotMatch(build + upload, /DEVELOPER_DIR:/);
  assert.match(upload, /run: node tools\/actions-ios-release\.mjs upload/);
  assert.match(upload, /secrets\.APPLE_API_PRIVATE_KEY/);
  assert.doesNotMatch(upload, /secrets\.APPLE_IOS_/);
  assert.match(
    create,
    /path: \$\{\{ runner\.temp \}\}\/ios-testflight\/upload-\*\.json/,
  );
  assert.doesNotMatch(verify, /APPLE_IOS_|actions-ios-release/);
  const publish = job(cd, "publish");
  assert.doesNotMatch(publish, /ios-build|ios-release|altool/);
});

const workflowActions = new Map([
  [
    "deploy-architecture",
    ["actions/upload-pages-artifact", "actions/deploy-pages"],
  ],
  ["deploy-website", ["actions/upload-artifact"]],
  ["publish-macos", ["./.github/workflows/slack-notify.yml"]],
  [
    "release-macos",
    [
      "actions/cache/restore",
      "actions/cache/save",
      "actions/attest-build-provenance",
      "actions/upload-artifact",
      "./.github/workflows/slack-notify.yml",
    ],
  ],
  ["sonarcloud", ["SonarSource/sonarqube-scan-action"]],
  ["verify", ["actions/upload-artifact"]],
]);

function isAllowedAction(workflow, reference) {
  const allowed = workflowActions.get(workflow) ?? [];
  if (reference.startsWith("./")) return allowed.includes(reference);
  const match = /^([^@]+)@[0-9a-f]{40}$/i.exec(reference);
  return (
    match !== null &&
    (match[1] === "actions/checkout" || allowed.includes(match[1]))
  );
}

test("workflow Action updates retain the allowlist and require full commit SHAs", () => {
  const sha = "0".repeat(40);
  const action = "actions/cache/save";
  const local = "./.github/workflows/slack-notify.yml";
  for (const pin of [sha, "a".repeat(40)])
    assert.ok(isAllowedAction("release-macos", `${action}@${pin}`));
  for (const ref of ["main", "v5", "abc1234", "z".repeat(40)])
    assert.equal(isAllowedAction("release-macos", `${action}@${ref}`), false);
  assert.equal(isAllowedAction("verify", `${action}@${sha}`), false);
  assert.equal(isAllowedAction("verify", `example/unknown@${sha}`), false);
  assert.ok(isAllowedAction("release-macos", local));
  assert.equal(isAllowedAction("release-macos", `${local}@${sha}`), false);
  assert.equal(isAllowedAction("verify", local), false);
});

test("workflows use the shared CLI and pinned actions", () => {
  assert.deepEqual(
    readdirSync(new URL("../.github/workflows/", import.meta.url)).sort(),
    [...pipelineWorkflows, "notify-slack", "slack-notify", "deploy-backend"]
      .map((name) => `${name}.yml`)
      .sort(),
  );
  assert.equal(
    existsSync(new URL("../.github/actions", import.meta.url)),
    false,
  );
  assert.equal(
    existsSync(new URL("../.github/disabled-workflows", import.meta.url)),
    false,
  );
  for (const name of pipelineWorkflows) {
    const workflow = read(name);
    for (const match of workflow.matchAll(/uses: (\S+)/g))
      assert(isAllowedAction(name, match[1]), `${name}: ${match[1]}`);
    assert.equal(
      workflow.match(/^ {4}continue-on-error:/gm)?.length ?? 0,
      name === "release-macos" ? 1 : 0,
    );
    for (const step of workflow.split(/\n {6}- /).slice(1))
      if (/^(?: {8})?continue-on-error: true/m.test(step))
        assert.match(
          step,
          /release-build-cache\.mjs|actions\/cache\/|run: bash tools\/verify-ios-simulator\.sh|name: ios-beta-upload-/,
        );
    assert.doesNotMatch(workflow, /run: \||run: >|pull_request_target/);
    for (const match of workflow.matchAll(/run: ([^\n]+)/g)) {
      if (
        ["verify", "deploy-architecture"].includes(name) &&
        [
          'gem install asciidoctor --version 2.0.26 --no-document --user-install --bindir "$RUNNER_TEMP/bin"',
          'python3 tools/build-architecture.py "$RUNNER_TEMP/architecture"',
        ].includes(match[1])
      )
        continue;
      if (
        name === "verify" &&
        ["exit 1", "bash tools/verify-ios-simulator.sh"].includes(match[1])
      )
        continue;
      if (
        name === "release-macos" &&
        match[1] === "bash tools/build-ios-release.sh"
      )
        continue;
      assert.match(
        match[1],
        name === "deploy-hosting" &&
          match[1].includes("infrastructure/production/")
          ? /^node infrastructure\/production\/immutable\/continuous-deploy\.mjs$/
          : name === "deploy-website"
            ? /^(?:node tools\/wait-for-hosting\.mjs(?: --check)?|python3 tools\/pipeline-bootstrap\.py|node tools\/npm-ci\.mjs client|node website\/site\.mjs --build|python3 tools\/pipeline-container\.py website prepared website\/dist|python3 infrastructure\/production\/immutable\/website_content\.py deploy website\/dist "\$WEBSITE_SOURCE_REVISION")$/
            : name === "verify" && match[1].endsWith(" -IncludeClient")
              ? /^\.\/tools\/test-windows-arm64\.ps1 -IncludeClient$/
              : ["verify", "release-macos"].includes(name) &&
                  match[1].endsWith(".ps1")
                ? /^\.\/tools\/(?:build-windows-installer-preview|probe-windows-webview2|test-windows(?:-release)?-arm64)\.ps1$/
                : /^(?:python tools\/pipeline-bootstrap\.py|python3 tools\/pipeline-(?:bootstrap|container)\.py|node tools\/[a-z-]+\.mjs)(?: [a-z-]+)*(?: --[a-z-]+(?: [a-z-]+)?)*$/,
      );
    }
    assert.match(workflow, /persist-credentials: false/);
    for (const body of workflow
      .split(/\n {2}[a-z][a-z0-9-]*:\n/)
      .slice(1)
      .filter((body) => body.includes("    steps:"))) {
      if (
        ["verify", "deploy-architecture"].includes(name) &&
        body.includes("run: gem install asciidoctor")
      ) {
        assert.match(body, /run: python3 tools\/build-architecture\.py/);
      } else if (name === "deploy-architecture" && !body.includes("run: ")) {
        assert.match(body, /uses: actions\/deploy-pages@/);
      } else if (
        name === "verify" &&
        body.includes("probe-windows-webview2.ps1")
      ) {
        assert.match(body, /image: \[windows-2025, windows-11-arm\]/);
        assert.doesNotMatch(
          body,
          /secrets\.|permissions: write|upload-artifact/,
        );
      } else if (
        name === "verify" &&
        body.includes("runs-on: windows-11-arm")
      ) {
        assert.match(body, /run: \.\/tools\/test-windows-arm64\.ps1/);
      } else if (
        name === "release-macos" &&
        (body.includes("test-windows-release-arm64.ps1") ||
          body.includes("steps: *qualify-windows"))
      ) {
        assert.match(body, /runs-on: windows-11-arm/);
        assert.doesNotMatch(body, /environment:|secrets\./);
      } else if (
        name === "verify" &&
        body.includes("Build unsigned ARM64 installer preview")
      ) {
        assert.match(body, /run: python tools\/pipeline-bootstrap\.py/);
      } else if (
        name === "release-macos" &&
        body.includes("steps: *creator-steps")
      ) {
        assert.match(body, /runs-on: xcode-27/);
        assert.match(body, /environment: macos-release/);
      } else if (body.includes("run: node ")) {
        const python = body.includes("runs-on: windows-2025")
          ? "python"
          : "python3";
        const bootstrap = `run: ${python} tools/pipeline-bootstrap.py`;
        assert.ok(body.includes(bootstrap));
        assert.ok(body.indexOf(bootstrap) < body.indexOf("run: node "));
      } else {
        assert.match(body, /run: python3 tools\/pipeline-container\.py/);
      }
    }
    const otherJobs =
      name === "verify"
        ? workflow.replace(job(workflow, "macos-compatibility"), "")
        : workflow;
    assert.doesNotMatch(otherJobs, /runs-on: macos-1[0-9]/);
    assert.doesNotMatch(
      workflow,
      /runs-on: windows(?!(?:-2025|-11-arm)\b)|--target.*(?:ios|android)/,
    );
  }
});

test("PR verification requires the static architecture build", () => {
  const workflow = read("verify");
  const architecture = job(workflow, "architecture");
  assert.match(architecture, /python3 tools\/build-architecture\.py/);
  assert.doesNotMatch(architecture, /permissions:|secrets\./);
  const required = job(workflow, "required");
  assert.match(required, /needs:[\s\S]*architecture,/);
  assert.match(
    required,
    /if: needs\.architecture\.result != 'success'\n\s+run: exit 1/,
  );
});

test("Pages publishes only the validated artifact from the canonical main branch", () => {
  const workflow = read("deploy-architecture");
  const build = job(workflow, "build");
  const deploy = job(workflow, "deploy");
  assert.match(workflow, /push:\n {4}branches: \[main\]/);
  assert.match(workflow, /workflow_dispatch:/);
  assert.doesNotMatch(workflow, /pull_request|secrets\.|contents: write/);
  assert.match(build, /github.repository == 'getsituate\/situate'/);
  assert.match(build, /github.ref == 'refs\/heads\/main'/);
  assert.match(build, /vars.ARCHITECTURE_PAGES_ENABLED == 'true'/);
  assert.doesNotMatch(build, /pages: write|id-token: write/);
  assert.ok(
    build.indexOf("tools/build-architecture.py") <
      build.indexOf("actions/upload-pages-artifact@"),
  );
  assert.match(build, /path: .*runner.temp.*\/architecture/);
  assert.match(deploy, /needs: build/);
  assert.match(deploy, /pages: write\n {6}id-token: write/);
  assert.match(deploy, /name: github-pages/);
  assert.match(deploy, /uses: actions\/deploy-pages@/);
});

test("macOS delivery has no hosted checkpoint recovery workflow", () => {
  for (const workflow of ["release-recovery", "release-launch-trace"])
    assert.equal(
      existsSync(
        new URL(`../.github/workflows/${workflow}.yml`, import.meta.url),
      ),
      false,
    );
});

test("verification jobs depend on planning and aggregate every selected receipt", () => {
  for (const name of ["verify", "release-macos"]) {
    const workflow = read(name);
    assert.doesNotMatch(
      workflow.split(/\n {2}(?:create|windows-build):/)[0],
      /secrets\.|actions: write|contents: write|packages: write|ACTIONS_RUNTIME/,
    );
    assert.match(
      job(workflow, "plan"),
      /outputs:[\s\S]*plan:.*steps\.plan\.outputs\.plan[\s\S]*digest:/,
    );
    const shared = ["tooling-macos", "macos-code", "macos-native"];
    const independent = Object.entries(laneHosts).filter(
      ([id, host]) =>
        !shared.includes(id) && (name === "verify" || host === "linux"),
    );
    for (const [id, host] of independent) {
      const lane = job(workflow, id);
      assert.match(lane, /needs: plan\n/);
      const runner =
        id === "macos-compatibility"
          ? "macos-15-intel"
          : host === "macos"
            ? "macos-latest"
            : host === "windows"
              ? "windows-2025"
              : "ubuntu-24.04";
      assert.ok(lane.includes(`runs-on: ${runner}\n`));
      if (id === "macos-compatibility")
        assert.match(
          lane,
          /DEVELOPER_DIR: \/Applications\/Xcode_26\.3\.app\/Contents\/Developer/,
        );
      assert.ok(
        lane.includes(
          name === "verify"
            ? `fromJSON(needs.plan.outputs.lanes), '${id}')`
            : `.lanes.*.id, '${id}')`,
        ),
      );
      assert.match(lane, /receipt:.*steps\.lane\.outputs\.receipt/);
      assert.match(lane, /PIPELINE_PLAN_DIGEST:.*needs\.plan\.outputs\.digest/);
      assert.match(lane, /PIPELINE_PLAN:.*needs\.plan\.outputs\.plan/);
      assert.match(lane, /ref:.*github\.sha/);
      assert.doesNotMatch(lane, /needs: \[/);
      if (host !== "linux" || id === "docker-integration") {
        assert.ok(
          lane.indexOf("actions-adapter.mjs setup") <
            lane.indexOf("actions-adapter.mjs lane"),
        );
        assert.match(lane, /pipeline-bootstrap\.py/);
        if (host === "windows")
          assert.doesNotMatch(lane, /source-reuse|secrets\./);
      } else {
        assert.ok(
          lane.includes(
            `pipeline-container.py actions lane --workflow ${name === "verify" ? "verify" : "create"} --lane ${id}\n`,
          ),
        );
        assert.doesNotMatch(
          lane,
          /pipeline-bootstrap|run: node |actions-adapter\.mjs setup/,
        );
      }
    }
    const aggregate = job(workflow, "required");
    assert.match(
      aggregate,
      name === "verify"
        ? /if: always\(\)/
        : /needs\.plan\.outputs\.enabled == 'true'/,
    );
    for (const consumer of [
      aggregate,
      ...(name === "release-macos" ? [job(workflow, "create")] : []),
    ]) {
      const jobs = [
        ...independent.map(([id]) => id),
        name === "verify" ? "macos-arm64" : "pr-status",
      ];
      for (const id of jobs) {
        assert.ok(consumer.split("    if:")[0].includes(`        ${id},\n`));
        for (const line of consumer.match(/PIPELINE_NEEDS:.*$/gm) ?? [])
          assert.ok(line.includes(`toJSON(needs.${id})`));
      }
    }
    assert.match(aggregate, /PIPELINE_NEEDS:.*format\(/);
    assert.match(aggregate, /toJSON\(needs\.plan\.result\)/);
    assert.doesNotMatch(aggregate, /toJSON\(needs\)/);
    assert.match(aggregate, /pipeline-container\.py actions aggregate/);
  }
});

test("failed PR browser checks publish app and email screenshot comparisons", () => {
  const browser = job(read("verify"), "browser");
  assert.match(
    browser,
    /if: failure\(\)\n\s+uses: actions\/upload-artifact@[^\n]+\n\s+with:\n\s+name: email-visual-report\n\s+path: test-results\/email-visual\//,
  );
  assert.match(
    browser,
    /if: failure\(\)\n\s+uses: actions\/upload-artifact@[^\n]+\n\s+with:\n\s+name: app-visual-report\n\s+path: client\/test-results\/visual-report\//,
  );
});

test("the desktop CD builds Windows for the reserved version before creating the shared release", () => {
  const workflow = read("release-macos");
  const build = job(workflow, "windows-build");
  const creator = job(workflow, "create");
  assert.match(build, /environment: windows-release/);
  assert.match(
    build,
    /if: \$\{\{ !cancelled\(\) && github\.ref_protected && needs\.plan\.outputs\.enabled == 'true' && needs\.required\.result == 'success' && needs\.hosting-ready\.result == 'success' && needs\.plan\.outputs\.app_impact == 'true' \}\}/,
  );
  assert.doesNotMatch(
    workflow,
    /WINDOWS_RELEASE_ENABLED|needs\.plan\.outputs\.windows/,
  );
  assert.match(
    build,
    /target: x86_64-pc-windows-msvc[\s\S]*target: aarch64-pc-windows-msvc/,
  );
  assert.match(
    build,
    /SITUATE_WINDOWS_RELEASE_VERSION:.*steps\.reservation\.outputs\.version/,
  );
  assert.match(
    build,
    /TAURI_SIGNING_PRIVATE_KEY:.*secrets\.TAURI_SIGNING_PRIVATE_KEY/,
  );
  assert.match(
    build,
    /run: \.\/tools\/build-windows-installer-preview\.ps1\n {8}env:\n(?: {10}[^\n]+\n)*? {10}SITUATE_GOOGLE_TEST_CLIENT_ID:.*vars\.SITUATE_GOOGLE_TEST_CLIENT_ID.*\n {10}SITUATE_GOOGLE_TEST_CLIENT_SECRET:.*secrets\.SITUATE_GOOGLE_TEST_CLIENT_SECRET/,
  );
  assert.doesNotMatch(build, /contents: write|SSH/);
  const qualification = job(workflow, "windows-qualification");
  assert.match(
    qualification,
    /needs: windows-build\n {4}if: \$\{\{ !cancelled\(\) && github\.ref_protected && needs\.windows-build\.result == 'success' \}\}\n {4}runs-on: windows-11-arm/,
  );
  assert.match(
    qualification,
    /test-windows-arm64\.ps1[\s\S]*test-windows-release-arm64\.ps1[\s\S]*upload-artifact/,
  );
  assert.match(qualification, /^ {4}continue-on-error: true$/m);
  assert.match(qualification, /^ {4}steps: &qualify-windows$/m);
  assert.match(qualification, /uploaded: \$\{\{ steps\.receipt\.outcome \}\}/);
  assert.match(
    qualification,
    /- id: receipt\n +uses: actions\/upload-artifact@/,
  );
  const gate = job(workflow, "windows-runner-loss");
  assert.match(gate, /needs: \[windows-build, windows-qualification\]/);
  assert.match(
    gate,
    /!cancelled\(\) && github\.ref_protected && needs\.windows-build\.result == 'success' && needs\.windows-qualification\.outputs\.uploaded != 'success'/,
  );
  assert.match(gate, /checks: read/);
  assert.match(
    gate,
    /run: node tools\/actions-windows-release\.mjs check-runner-loss/,
  );
  const retry = job(workflow, "windows-qualification-retry");
  assert.match(
    retry,
    /needs: windows-runner-loss\n +if: \$\{\{ !cancelled\(\) && needs\.windows-runner-loss\.result == 'success' \}\}/,
  );
  assert.match(retry, /runs-on: windows-11-arm/);
  assert.match(retry, /^ {4}steps: \*qualify-windows$/m);
  assert.doesNotMatch(
    qualification + gate + retry,
    /environment:|secrets\.|: write|^ {6,}(?:- )?continue-on-error/m,
  );
  assert.doesNotMatch(gate + retry, /continue-on-error/);
  assert.match(
    creator,
    /create-stage --stage inputs[\s\S]*actions-windows-release\.mjs reservation/,
  );
  assert.match(
    creator,
    /- run: node tools\/actions-windows-release\.mjs collect[\s\S]*create-stage --stage github/,
  );
});

test("PR verification fails if selected native ARM64 tests cannot run or fail", () => {
  const workflow = read("verify");
  const arm = job(workflow, "windows-arm64-native");
  const x64 = job(workflow, "windows-native");
  assert.equal(
    arm.match(/^ {4}if: (.+)$/m)?.[1],
    x64.match(/^ {4}if: (.+)$/m)?.[1],
  );
  assert.match(arm, /runs-on: windows-11-arm/);
  assert.match(arm, /ref: \$\{\{ github\.sha \}\}/);
  assert.match(arm, /run: \.\/tools\/test-windows-arm64\.ps1 -IncludeClient/);
  const script = readFileSync(
    new URL("./test-windows-arm64.ps1", import.meta.url),
    "utf8",
  );
  assert.match(
    script,
    /if \(\$IncludeClient\) \{\s+node tools\/test-windows\.mjs frontend\s+\$packages \+= @\('-p', 'situate-client'\)/,
  );
  assert.match(
    script,
    /cargo test .* --locked --target \$target --no-fail-fast @packages/,
  );
  assert.doesNotMatch(arm, /secrets\.|continue-on-error/);
  const required = job(workflow, "required");
  assert.match(required.split("    if:")[0], /windows-arm64-native,/);
  assert.match(
    required,
    /contains\(fromJSON\(needs\.plan\.outputs\.lanes\), 'windows-native'\) && needs\.windows-arm64-native\.result != 'success'\s+run: exit 1/,
  );
});

test("the ARM64 installer job stages architecture-specific preview artifacts", () => {
  const workflow = read("verify");
  const lane = job(workflow, "windows-arm64-installer");
  assert.match(
    lane,
    /SITUATE_WINDOWS_INSTALLER_TARGET: aarch64-pc-windows-msvc/,
  );
  assert.match(lane, /run: \.\/tools\/build-windows-installer-preview\.ps1/);
  assert.match(lane, /name: windows-installer-preview-arm64-/);
  assert.match(lane, /name: windows-update-pair-arm64-/);
  assert.doesNotMatch(job(workflow, "required"), /windows-arm64-installer/);
});

test("Windows verify requires a native receipt and uploads the CI build after it passes", () => {
  const workflow = read("verify");
  const lane = job(workflow, "windows-native");
  assert.match(lane, /runs-on: windows-2025/);
  assert.match(lane, /ref:.*github\.sha/);
  assert.match(lane, /contents: read/);
  assert.doesNotMatch(
    lane,
    /secrets\.|environment:|continue-on-error|source-reuse/,
  );
  assert.match(lane, /steps\.lane\.outputs\.receipt/);
  assert.match(
    lane,
    /lane --workflow verify --lane windows-native[\s\S]*upload-artifact/,
  );
  assert.match(lane, /situate-windows-ci\/artifact\//);
  assert.match(lane, /if-no-files-found: error/);
  const required = job(workflow, "required");
  assert.match(required.split("    if:")[0], /windows-native/);
  assert.equal(
    (required.match(/toJSON\(needs\.windows-native\)/g) ?? []).length,
    1,
  );
});

test("the Windows VM artifact is separate from required verification and release builds", () => {
  const workflow = read("verify");
  const smoke = job(workflow, "windows-smoke-build");
  assert.match(smoke, /head\.repo\.full_name == github\.repository/);
  assert.match(smoke, /github\.head_ref == 'windows-support'/);
  assert.match(smoke, /runs-on: windows-2025/);
  assert.match(smoke, /ref:.*github\.sha/);
  assert.match(
    smoke,
    /build-windows-smoke\.mjs windows-smoke-artifact[\s\S]*upload-artifact/,
  );
  assert.match(smoke, /name: windows-smoke-x64-/);
  assert.match(smoke, /path: windows-smoke-artifact\//);
  assert.doesNotMatch(job(workflow, "required"), /windows-smoke-build/);
  assert.doesNotMatch(
    read("release-macos"),
    /windows-smoke-build|build-windows-smoke/,
  );
});

test("Verify runs selected ARM64 lanes on one runner with independent step results", () => {
  const workflow = read("verify");
  const shared = job(workflow, "macos-arm64");
  assert.equal(workflow.match(/^ {4}runs-on: .*xcode-27/gm)?.length, 1);
  assert.match(shared, /needs: plan\n/);
  assert.match(shared, /ref:.*github\.sha/);
  assert.match(shared, /PIPELINE_PLAN_DIGEST:.*needs\.plan\.outputs\.digest/);
  assert.match(shared, /PIPELINE_PLAN:.*needs\.plan\.outputs\.plan/);
  assert.equal(shared.match(/pipeline-bootstrap\.py/g)?.length, 1);
  const [jobHeader, steps] = shared.split("    steps:\n");
  for (const id of ["tooling-macos", "macos-code", "macos-native"]) {
    assert.doesNotMatch(workflow, new RegExp(`^  ${id}:`, "m"));
    assert.ok(jobHeader.includes(`.outputs.lanes), '${id}')`));
    assert.ok(jobHeader.includes(`${id}-result: \${{ steps.${id}.outcome }}`));
    assert.ok(
      jobHeader.includes(`${id}-receipt: \${{ steps.${id}.outputs.receipt }}`),
    );
    const setup = steps.split(`- id: setup-${id}\n`)[1]?.split("      - ")[0];
    assert.ok(setup?.includes(`.outputs.lanes), '${id}')`));
    assert.ok(
      setup.includes("!cancelled() && steps.bootstrap.outcome == 'success'"),
    );
    assert.ok(setup.includes(`setup --workflow verify --lane ${id}`));
    const execution = steps.split(`- id: ${id}\n`)[1]?.split("      - ")[0];
    assert.ok(execution?.includes(`name: ${id}\n`));
    assert.ok(
      execution.includes(
        `!cancelled() && steps.setup-${id}.outcome == 'success'`,
      ),
    );
    assert.ok(execution.includes(`lane --workflow verify --lane ${id}`));
    assert.equal(
      execution.includes("CARGO_PROFILE_TEST_DEBUG: line-tables-only"),
      id === "macos-code",
    );
    assert.equal(
      execution.includes('SITUATE_TOOL_BUILD_SLOTS: "1"'),
      id === "macos-code" || id === "macos-native",
    );
    assert.doesNotMatch(execution, /continue-on-error/);
  }
  assert.match(
    shared,
    /tools\/actions-adapter\.mjs desktop\n[\s\S]*?steps\.desktop\.outcome == 'success'/,
  );
});

test("only signed creation allocates a Mac after integrated verification", () => {
  const workflow = read("release-macos");
  const create = job(workflow, "create");
  assert.match(create, /runs-on: xcode-27\n/);
  assert.doesNotMatch(create, /matrix:|source-reuse|lane --workflow create/);
  for (const runner of workflow
    .replace(create, "")
    .replace(job(workflow, "create-retry"), "")
    .matchAll(/^ {4}runs-on: (.+)$/gm))
    assert.match(runner[1], /^(ubuntu-24\.04|windows-2025|windows-11-arm)$/);
  const evidence = job(workflow, "pr-status");
  assert.match(evidence, /runs-on: ubuntu-24\.04/);
  assert.match(evidence, /needs\.plan\.outputs\.has_macos == 'true'/);
  assert.match(evidence, /check-pr-status --workflow create/);
  assert.match(evidence, /coverage: .*steps\.verify\.outputs\.coverage/);
  assert.doesNotMatch(
    evidence,
    /continue-on-error|secrets\.|: write|environment:/,
  );
  for (const id of ["windows-build", "create"])
    assert.match(job(workflow, id), /needs\.required\.result == 'success'/);
});

test("release creation requests another Mac only after a confirmed allocation failure", () => {
  const workflow = read("release-macos");
  const create = job(workflow, "create");
  const gate = job(workflow, "create-runner-check");
  const retry = job(workflow, "create-retry");
  assert.match(create, /checkout: \$\{\{ steps\.checkout\.outcome \}\}/);
  assert.match(
    create,
    /steps: &creator-steps\n +- uses: actions\/checkout@\w+\n +id: checkout/,
  );
  assert.match(gate, /needs: \[plan, required, hosting-ready, create\]/);
  const condition = create.match(/^ {4}if: .+$/m)[0];
  assert.equal(
    gate.match(/^ {4}if: .+$/m)[0],
    condition.replace(
      "!cancelled()",
      "always() && github.ref_protected && needs.create.outputs.checkout == '' && needs.create.outputs.release_id == ''",
    ),
  );
  assert.match(gate, /attempt: \$\{\{ github\.run_attempt \}\}/);
  assert.match(gate, /actions: read\n +checks: read\n +contents: read/);
  assert.match(
    gate,
    /run: node tools\/actions-windows-release\.mjs check-unassigned-creator/,
  );
  assert.doesNotMatch(gate, /: write|secrets\.|environment:|continue-on-error/);
  const inputs = (body) =>
    body
      .match(/needs:\s*\[([^\]]+)\]/)[1]
      .trim()
      .split(/,\s*/);
  assert.deepEqual(inputs(retry), ["create-runner-check", ...inputs(create)]);
  assert.equal(
    retry.match(/^ {4}if: .+$/m)[0],
    condition.replace(
      "!cancelled()",
      "!cancelled() && needs.create-runner-check.result == 'success' && needs.create-runner-check.outputs.attempt == github.run_attempt",
    ),
  );
  for (const [field, anchor] of Object.entries({
    concurrency: "release-lock",
    outputs: "creator-outputs",
    permissions: "creator-permissions",
    env: "creator-env",
    steps: "creator-steps",
  })) {
    assert.ok(create.includes(`    ${field}: &${anchor}\n`));
    assert.ok(retry.includes(`    ${field}: *${anchor}\n`));
  }
  assert.match(
    retry,
    /runs-on: xcode-27\n {4}environment: macos-release\n {4}timeout-minutes: 360/,
  );
  assert.doesNotMatch(retry, /continue-on-error|^ {4}name:/m);
});

test("Verify aggregates native results without signing or uploading test evidence", () => {
  const workflow = read("verify");
  for (const id of ["macos-arm64", "macos-compatibility"])
    assert.match(job(workflow, id), /SITUATE_TOOL_BUILD_SLOTS: "1"/);
  const intel = job(workflow, "macos-compatibility");
  assert.match(intel, /^ {4}timeout-minutes: 75$/m);
  assert.doesNotMatch(intel, /release-build-cache|actions\/cache/);
  assert.doesNotMatch(
    workflow,
    /attestations:|attest-build-provenance|id-token: write|outputs\.evidence|source-evidence/,
  );
  assert.doesNotMatch(job(workflow, "required"), /upload-artifact|GH_TOKEN/);
});

test("only release creation restores Swift build state and saves it after a successful build", () => {
  const verify = read("verify");
  const release = read("release-macos");
  const create = job(release, "create");
  assert.doesNotMatch(verify, /swift_cache|swift-plan/);
  assert.doesNotMatch(release.replace(create, ""), /swift_cache|swift-plan/);
  assert.match(create, /release-build-cache\.mjs swift-plan/);
  assert.match(
    create,
    /id: swift_cache_restore[\s\S]*?actions\/cache\/restore@[a-f0-9]+[\s\S]*?restore-keys: .*steps\.swift_cache_plan\.outputs\.restore-key[\s\S]*?id: build/,
  );
  assert.match(
    create,
    /if: steps\.build\.outcome == 'success'[^\n]*steps\.swift_cache_restore\.outputs\.cache-hit != 'true'\n +continue-on-error: true\n +uses: actions\/cache\/save@/,
  );
});

test("Linux suites execute on the integrated release instead of reusing PR runs", () => {
  const workflow = read("release-macos");
  for (const id of ["frontend", "rust", "browser", "browser-webkit"]) {
    const body = job(workflow, id);
    assert.doesNotMatch(
      body,
      /steps\.reuse|source-reuse|GH_TOKEN|attestations:|pull-requests:/,
    );
    assert.ok(body.includes(`actions lane --workflow create --lane ${id}`));
  }
  const controller = job(workflow, "pr-status");
  for (const permission of ["actions", "pull-requests"])
    assert.ok(controller.includes(`${permission}: read`));
  assert.doesNotMatch(controller, /: write|attestations:/);
});

test("PR check covers draft, ready, fork and merge-queue events without path filtering or secrets", () => {
  const workflow = read("verify");
  assert.match(workflow, /ready_for_review, converted_to_draft/);
  assert.match(workflow, /merge_group:/);
  assert.match(workflow, /name: PR verification/);
  assert.doesNotMatch(
    workflow,
    /paths:|paths-ignore:|secrets\.|environment:|schedule:|push:/,
  );
});

test("creator can follow a successful aggregate when unselected lanes were skipped", () => {
  const creator = job(read("release-macos"), "create");
  assert.match(
    creator,
    /if: \$\{\{ !cancelled\(\) && needs\.plan\.outputs\.enabled == 'true' && needs\.required\.result == 'success' && needs\.hosting-ready\.result == 'success' && needs\.plan\.outputs\.app_impact == 'true' \}\}/,
  );
});

test("macOS release serializes planning through automatic publication and keeps only one pending push", () => {
  const workflow = read("release-macos"),
    publisher = read("publish-macos");
  assert.match(
    workflow.split("jobs:")[0],
    /^concurrency:\n {2}group: situate-release-create\n {2}cancel-in-progress: false$/m,
  );
  assert.match(job(workflow, "publish"), /needs: \[create, create-retry\]/);
  assert.match(
    job(workflow, "publish"),
    /if: \$\{\{ !cancelled\(\) && \(needs\.create\.outputs\.release_id != '' \|\| needs\.create-retry\.outputs\.release_id != ''\) \}\}/,
  );
  assert.match(
    job(workflow, "publish"),
    /PIPELINE_RELEASE_ID: \$\{\{ needs\.create\.outputs\.release_id \|\| needs\.create-retry\.outputs\.release_id \}\}/,
  );
  assert.match(
    job(workflow, "create"),
    /release_id: \$\{\{ steps\.attest_release\.outcome == 'success' && steps\.github_release\.outputs\.release_id \|\| '' \}\}/,
  );
  assert.match(publisher, /workflow_dispatch:/);
  assert.doesNotMatch(publisher, /workflow_run:|workflow_call:/);
  for (const effect of [
    job(workflow, "create"),
    job(workflow, "publish"),
    job(publisher, "publish"),
  ]) {
    assert.match(effect, /group: situate-release-effects/);
    assert.match(effect, /cancel-in-progress: false/);
  }
});

test("release creation attests the qualified inventory and exact release ID before TestFlight", () => {
  const creator = job(read("release-macos"), "create");
  assert.match(creator, /id-token: write\n {6}attestations: write/);
  assert.match(
    creator,
    /create-stage --stage qualify[\s\S]*?create-stage --stage github[\s\S]*?id: attest_release[\s\S]*?id: ios-build/,
  );
  const attest = creator.split("id: attest_release")[1].split("\n      - ")[0];
  assert.match(attest, /uses: actions\/attest-build-provenance@[a-f0-9]{40}/);
  assert.match(
    attest,
    /subject-digest: sha256:\$\{\{ steps\.github_release\.outputs\.evidence_sha256 \}\}/,
  );
  assert.match(
    attest,
    /subject-name: github-release-\$\{\{ steps\.github_release\.outputs\.release_id \}\}\.json/,
  );
});

test("paused releases skip planning and source work", () => {
  const workflow = read("release-macos");
  const plan = job(workflow, "plan");
  assert.match(plan, /environment: macos-release/);
  assert.match(plan, /release-selection --workflow create/);
  assert.match(plan, /PIPELINE_RELEASE_ENABLED:.*vars\.MACOS_RELEASE_ENABLED/);
  assert.match(plan, /if: steps\.selection\.outputs\.enabled == 'true'/);
  const sourceJobs = Object.keys(laneHosts).filter(
    (id) => laneHosts[id] === "linux",
  );
  for (const id of [...sourceJobs, "pr-status"]) {
    assert.match(job(workflow, id), /needs\.plan\.outputs\.enabled == 'true'/);
    assert.doesNotMatch(job(workflow, id), /concurrency:/);
  }
});

test("hosting CD uses the provider from the protected production environment", () => {
  const deploy = read("deploy-hosting");
  const verify = read("verify-hosting");
  const production = deploy.split("\n  production:\n")[1];
  assert.match(production, /environment: hosting-production/);
  assert.match(production, /vars\.HOSTING_PRODUCTION_ENABLED == 'true'/);
  assert.match(production, /HCLOUD_TOKEN: \$\{\{ secrets\.HCLOUD_TOKEN \}\}/);
  assert.match(
    deploy,
    /^on:\n {2}push:\n {4}branches: \[main\]\n {2}workflow_dispatch:\n {4}inputs:\n/m,
  );
  const triggers = deploy.split("\npermissions:")[0];
  assert.deepEqual(triggers.match(/^ {6}[\w-]+:/gm), [
    "      backend_ingress:",
  ]);
  assert.match(triggers, /^ {8}type: string\n {8}required: false$/m);
  assert.match(
    production,
    /BACKEND_INGRESS_APPROVAL: \$\{\{ inputs\.backend_ingress \}\}/,
  );
  assert.match(production, /github\.ref == 'refs\/heads\/main'/);
  assert.match(production, /github\.event_name == 'workflow_dispatch'/);
  assert.doesNotMatch(
    deploy + verify,
    /setup-terraform|TF_CLOUD_ORGANIZATION|SITUATE_HCP_WORKSPACE_ID|TF_TOKEN_app_terraform_io/,
  );
});

test("backend delivery serializes with hosting and verifies the target before delivery", () => {
  const workflow = read("deploy-backend");
  const body = job(workflow, "deploy");
  assert.match(workflow, /^on:\n {2}push:\n {4}branches: \[main\]/m);
  assert.doesNotMatch(workflow, /^ {2}(workflow_run|pull_request):|paths:/m);
  assert.match(workflow, /group: backend-delivery\s+cancel-in-progress: false/);
  assert.match(
    workflow,
    /BACKEND_ACTION: \$\{\{ inputs.operation \|\| 'rollout' \}\}/,
  );
  const plan = job(workflow, "plan");
  assert.match(plan, /needs: inventory/);
  assert.match(plan, /backend\/deploy\.py plan[\s\S]*verify-target\.mjs/);
  assert.doesNotMatch(plan, /: write|secrets\.HCLOUD_TOKEN/);
  const inventory = job(workflow, "inventory");
  for (const step of [inventory, body]) {
    assert.match(step, /github\.ref == 'refs\/heads\/main'/);
    assert.match(step, /github\.ref_protected/);
    assert.match(step, /vars\.BACKEND_DEPLOY_ENABLED == 'true'/);
    assert.match(step, /deployments: read/);
  }
  assert.match(inventory, /environment: hosting-production/);
  assert.match(inventory, /verify-target\.mjs --inventory/);
  assert.deepEqual(inventory.match(/secrets\.\w+/g), ["secrets.HCLOUD_TOKEN"]);
  assert.doesNotMatch(inventory, /: write|backend\/deploy\.py/);
  assert.match(body, /needs: \[inventory, plan, verify, publish\]/);
  assert.match(body, /needs\.plan\.outputs\.needed == 'true'/);
  assert.match(
    body,
    /needs\.verify\.result == 'success' && needs\.publish\.result == 'success'/,
  );
  assert.doesNotMatch(body, /'skipped'/);
  for (const field of [
    "plan.outputs.state",
    "verify.outputs.format",
    "publish.outputs.receipt",
    "publish.outputs.image_ref",
  ])
    assert.ok(body.includes("needs." + field));
  assert.match(body, /needs\.inventory\.outputs\.binding/);
  assert.match(body, /environment: backend-production/);
  assert.doesNotMatch(body, /: write|secrets\.HOSTING_|secrets\.HCLOUD_TOKEN/);
  for (const step of [body, job(read("deploy-hosting"), "production")]) {
    assert.match(step, /group: hosting-production\s+cancel-in-progress: false/);
    assert.match(step, /vars\.BACKEND_VOLUME_ID/);
  }
  assert.match(body, /verify-target\.mjs[\s\S]+backend\/deploy\.py/);
});

test("hosting waiters can read producer runs without production write permissions", () => {
  for (const [workflow, id] of [
    ["deploy-website", "website"],
    ["deploy-backend", "inventory"],
    ["release-macos", "hosting-ready"],
  ]) {
    const body = job(read(workflow), id);
    assert.match(
      body,
      /run: node tools\/wait-for-hosting\.mjs(?: --release)?\n/,
    );
    assert.match(body, /permissions:\n {6}actions: read\n/);
    assert.match(body, /^ {6}deployments: read$/m);
    assert.doesNotMatch(body, /(?:actions|contents|deployments): write/);
  }
});

test("website publication checks verified hosting independently of the hosting run", () => {
  const workflow = read("deploy-website");
  assert.match(workflow, /push:\n {4}branches: \[main\]/);
  assert.doesNotMatch(workflow, /workflow_run/);
  const body = job(workflow, "website");
  assert.match(body, /github.ref == 'refs\/heads\/main'/);
  assert.match(body, /environment: website-production/);
  assert.ok(
    body.indexOf("wait-for-hosting.mjs --check") <
      body.indexOf("website_content.py deploy"),
  );
  assert.deepEqual(
    [...body.matchAll(/secrets\.([A-Z_]+)/g)].map((match) => match[1]),
    ["WEBSITE_CONTENT_SSH_KEY"],
  );
});

test("the Slack failure notifier observes repository workflows on main", () => {
  const workflow = read("notify-slack");
  const sources = workflow.match(/workflows:\n([\s\S]*?)\n {4}types:/)?.[1];
  assert.ok(sources);
  assert.deepEqual(
    Array.from(sources.matchAll(/^ {6}- (.+)$/gm), ([, name]) => name).sort(),
    [
      ...pipelineWorkflows.map((name) => read(name).match(/^name: (.+)$/m)[1]),
      read("deploy-backend").match(/^name: (.+)$/m)[1],
      "Dependabot Updates",
    ].sort(),
  );
  assert.match(workflow, /types: \[completed\]/);
  assert.match(workflow, /branches: \[main\]/);
  assert.match(workflow, /head_repository\.full_name == github\.repository/);
  assert.match(workflow, /conclusion == 'failure'/);
  assert.match(workflow, /"pull_request","pull_request_target","merge_group"/);
  assert.match(workflow, /uses: \.\/\.github\/workflows\/slack-notify\.yml/);
  assert.match(
    workflow,
    /workflow_name: >-\s+\$\{\{ \(github\.event\.workflow_run\.event == 'dynamic' &&\s+startsWith\(github\.event\.workflow_run\.path, 'dynamic\/dependabot\/'\) && 'Dependabot Updates'\) \|\|\s+github\.event\.workflow_run\.name \}\}/,
  );
  assert.match(
    workflow,
    /run_title: \$\{\{ github\.event\.workflow_run\.display_title \|\| github\.event\.workflow_run\.name \}\}/,
  );
  assert.match(workflow, /secrets\.SLACK_FAILURE_WEBHOOK_URL/);
});

test("automatic publication uses the same protected job as manual recovery", () => {
  const manual = job(read("publish-macos"), "publish");
  const automatic = job(read("release-macos"), "publish");
  assert.match(automatic, /^ {4}runs-on: ubuntu-24\.04$/m);
  assert.match(automatic, /^ {4}environment: macos-publication$/m);
  assert.match(automatic, /attestations: read/);
  assert.doesNotMatch(automatic, /: write|id-token:/);
  assert.match(
    read("publish-macos"),
    /verify_on_macos:\n +description: [^\n]+\n +type: boolean\n +default: false/,
  );
  assert.doesNotMatch(automatic, /^ {4}uses:/m);
  assert.equal(
    automatic
      .replace(/^ {4}needs: \[create, create-retry\]\n/m, "")
      .replace(/^ {4}if: .+\n/m, "")
      .replace(
        "needs.create.outputs.release_id || needs.create-retry.outputs.release_id",
        "inputs.release_id",
      ),
    manual
      .replace(/^ {4}if: .+\n/m, "")
      .replace(
        "runs-on: ${{ inputs.verify_on_macos && 'macos-latest' || 'ubuntu-24.04' }}",
        "runs-on: ubuntu-24.04",
      ),
  );
  assert.equal(
    job(read("release-macos"), "notify-release"),
    job(read("publish-macos"), "notify-release"),
  );
});

test("the Slack changelog only follows a successful promotion of a selected release", () => {
  const workflow = read("publish-macos");
  const publish = job(workflow, "publish");
  const notify = job(workflow, "notify-release");
  assert.match(
    publish,
    /published_release_id: .*steps\.promote\.outcome == 'success' && steps\.plan\.outputs\.release_id/,
  );
  assert.match(
    publish,
    /id: promote\s+run: node tools\/actions-adapter\.mjs publish-run --workflow publish\s+if: steps\.plan\.outputs\.selected == 'true'/,
  );
  assert.match(notify, /needs: publish/);
  assert.doesNotMatch(notify, /vars\./);
  assert.match(
    notify,
    /^ {4}if: \$\{\{ !cancelled\(\) && needs\.publish\.result == 'success' && needs\.publish\.outputs\.published_release_id != '' \}\}$/m,
  );
  assert.match(
    notify,
    /release_id: .*needs\.publish\.outputs\.published_release_id/,
  );
  assert.match(notify, /uses: \.\/\.github\/workflows\/slack-notify\.yml/);
  assert.match(notify, /secrets\.SLACK_RELEASE_WEBHOOK_URL/);
  assert.doesNotMatch(publish, /SLACK_.*WEBHOOK/);
});

test("Slack notifications skip message composition and delivery without a webhook", () => {
  const notifier = read("slack-notify");
  assert.match(notifier, /SLACK_WEBHOOK_URL: .*secrets\.webhook_url/);
  assert.match(
    notifier,
    /\[\[ -n "\$SLACK_WEBHOOK_URL" \]\][\s\S]*?echo "configured=true" >> "\$GITHUB_OUTPUT"/,
  );
  assert.match(
    notifier,
    /id: message\s+if: steps\.webhook\.outputs\.configured == 'true'/,
  );
  assert.match(
    notifier,
    /id: post\s+if: steps\.message\.outcome == 'success' && steps\.message\.outputs\.recovered != 'true'/,
  );
});

test("Slack identifies failed workflows and macOS runner shortages", (t) => {
  if (spawnSync("jq", ["--version"]).error?.code === "ENOENT")
    return t.skip("jq is not installed");
  const script = read("slack-notify").match(
    / {10}(payload="\$RUNNER_TEMP\/slack-message\.json"\n[\s\S]*?^ {10}esac$)/m,
  )?.[1];
  assert.ok(script);
  const root = mkdtempSync(join(tmpdir(), "situate-slack-failure-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const gh = `gh() {
    case "$*" in
      'api --paginate --slurp repos/example/app/actions/runs/12/attempts/2/jobs?per_page=100')
        : > "$RUNNER_TEMP/jobs-requested"
        [[ -n "$JOBS" ]] && printf '%s\\n' "$JOBS";;
      'api --paginate --slurp repos/example/app/check-runs/31/annotations?per_page=100')
        [[ -n "$ANNOTATIONS" ]] && printf '%s\\n' "$ANNOTATIONS";;
      *) return 1;;
    esac
  }`;
  const unassigned = {
    id: 31,
    name: "macos-arm64",
    labels: ["macos-latest"],
    conclusion: "cancelled",
    runner_id: 0,
    steps: [],
  };
  const failed = { ...unassigned, id: 32, conclusion: "failure", runner_id: 9 };
  const gate = {
    ...failed,
    name: "Integrated verification",
    steps: [
      {
        name: "Run python3 tools/pipeline-container.py actions aggregate --workflow create",
        conclusion: "failure",
      },
    ],
  };
  const annotation = {
    annotation_level: "failure",
    message:
      "The job was not acquired by Runner of type hosted even after multiple attempts",
  };
  const creator = {
    ...unassigned,
    name: "Create GitHub Release",
    labels: ["xcode-27"],
  };
  const retry = { ...creator, name: "create-retry" };
  const windows = ["x64", "arm64"].map((arch) => ({
    ...failed,
    name: `Build Windows (${arch})`,
    labels: ["windows-2025"],
    steps: [
      {
        name: "Run node tools/actions-windows-release.mjs version",
        conclusion: "failure",
      },
    ],
  }));
  const published = [
    creator,
    { name: "create-runner-check", conclusion: "success" },
    { ...retry, runner_id: 7, conclusion: "success" },
    { name: "publish", conclusion: "success" },
    { name: "notify-release / send", conclusion: "success" },
    { name: "docker-integration", conclusion: "skipped" },
  ];
  const cases = [
    { jobs: published, recovered: true },
    { jobs: [...published, failed], expected: "failed on main" },
    {
      jobs: [{ ...creator, runner_id: 7 }, ...published.slice(1)],
      expected: "failed on main",
    },
    {
      jobs: published,
      total: published.length + 1,
      expected: "failed on main",
    },
    { jobs: published, workflow: "Publish macOS", expected: "failed on main" },
    ...published.slice(0, 5).map((missing) => ({
      jobs: published.filter((job) => job !== missing),
      annotations: null,
      expected: "failed on main",
    })),
    {
      jobs: [creator, ...windows],
      heading: "Release macOS: GitHub runner unavailable",
      expected: "Retry the run later",
    },
    {
      jobs: [{ ...creator, id: 33 }, retry, ...windows],
      heading: "Release macOS: GitHub runner unavailable",
      expected: "Retry the run later",
    },
    {
      jobs: [
        creator,
        { ...retry, runner_id: 7, conclusion: "success" },
        failed,
      ],
      expected: "failed on main",
    },
    {
      jobs: [
        creator,
        { ...windows[0], steps: [{ name: "Checkout", conclusion: "failure" }] },
      ],
      expected: "Check the other unsuccessful jobs",
    },
    {
      jobs: [creator, ...windows],
      annotations: null,
      expected: "failed on main",
    },
    {
      jobs: [unassigned, gate],
      heading: "Release macOS: GitHub runner unavailable",
      expected: "Retry the run later",
    },
    {
      jobs: [unassigned, gate, failed],
      expected: "Check the other unsuccessful jobs",
    },
    {
      jobs: [
        unassigned,
        { ...gate, steps: [{ name: "Checkout", conclusion: "failure" }] },
      ],
      expected: "Check the other unsuccessful jobs",
    },
    {
      jobs: [unassigned],
      workflow: "Publish macOS",
      heading: "Publish macOS: GitHub runner unavailable",
      expected: "Retry the run later",
    },
    { jobs: [failed], expected: "failed on main" },
    {
      jobs: [unassigned],
      annotations: [[{ ...annotation, annotation_level: "notice" }]],
      expected: "failed on main",
    },
    { jobs: [unassigned], annotations: null, expected: "failed on main" },
    { jobs: null, expected: "failed on main" },
    {
      jobs: [unassigned],
      workflow: "Verify",
      runTitle: "Verify",
      expected: "failed on main",
    },
    {
      jobs: null,
      workflow: "Dependabot Updates",
      runTitle: "npm_and_yarn in /. for cross-spawn - Update #12345",
      context: "npm_and_yarn in /. for cross-spawn - Update #12345 · attempt 2",
      expected: "failed on main",
    },
  ];
  for (const {
    jobs,
    total = jobs?.length,
    recovered = false,
    annotations = [[], [annotation]],
    workflow = "Release macOS",
    runTitle = "",
    heading = `${workflow} failed on main`,
    context = "Attempt 2",
    expected,
  } of cases) {
    const request = join(root, "jobs-requested");
    const output = join(root, "github-output");
    const message = join(root, "slack-message.json");
    rmSync(request, { force: true });
    rmSync(message, { force: true });
    writeFileSync(output, "");
    const result = spawnSync(
      "bash",
      ["-eo", "pipefail", "-c", `${gh}\n${script}`],
      {
        encoding: "utf8",
        env: {
          ...process.env,
          KIND: "failure",
          WORKFLOW_NAME: workflow,
          RUN_TITLE: runTitle,
          RUN_ID: "12",
          RUN_ATTEMPT: "2",
          RUNNER_TEMP: root,
          GITHUB_REPOSITORY: "example/app",
          GITHUB_SERVER_URL: "https://github.com",
          GITHUB_OUTPUT: output,
          JOBS:
            (jobs &&
              JSON.stringify([
                { total_count: total, jobs: jobs.slice(0, 1) },
                { total_count: total, jobs: jobs.slice(1) },
              ])) ||
            "",
          ANNOTATIONS: (annotations && JSON.stringify(annotations)) || "",
        },
      },
    );
    assert.ifError(result.error);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(
      readFileSync(output, "utf8"),
      recovered ? "recovered=true\n" : "",
    );
    if (recovered) {
      assert.equal(existsSync(message), false);
      continue;
    }
    const payload = JSON.parse(readFileSync(message, "utf8"));
    assert.equal(payload.blocks[0].text.text, heading);
    assert.equal(payload.blocks[1].text.text, context);
    assert.ok(payload.text.startsWith(`${heading}\n${context}`), payload.text);
    assert.ok(payload.text.includes(expected), payload.text);
    assert.equal(
      payload.text.includes("could not assign a macOS runner"),
      expected !== "failed on main",
    );
    assert.equal(existsSync(request), workflow.endsWith(" macOS"));
    assert.equal(
      payload.blocks.at(-1).text.text,
      "<https://github.com/example/app/actions/runs/12/attempts/2|Open failed run>",
    );
  }
});

test("Slack release notes preserve formatting and flag shortened messages", (t) => {
  const notifier = read("slack-notify");
  const filter = notifier.match(
    /jq -e --arg id .*? '\n([\s\S]*?)' "\$release" > "\$payload"/,
  )?.[1];
  assert.ok(filter);
  const marker = `<!-- situate-release:${"A".repeat(1500)}= -->`;
  const limit = 8000;
  const exact = "x".repeat(limit);
  const bodies = [
    `## Features\n\n### Chat dictation\n\nTranscribe on your Mac.\n\n## Changes\n\n### Plugins\n\nKeep <@U123> & *text* literal.\n\n${marker}`,
    `\r\n${marker}\r\n`,
    `${exact}\n\n${marker}`,
    `${exact}y\n\n${marker}`,
  ];
  const result = spawnSync(
    "jq",
    [
      "-ce",
      "--arg",
      "id",
      "12",
      "--arg",
      "url",
      "https://github.com/example/app/releases/tag/",
      "--slurpfile",
      "reasons",
      "/dev/null",
      filter,
    ],
    {
      encoding: "utf8",
      input: bodies
        .map((body) =>
          JSON.stringify({
            id: 12,
            draft: false,
            published_at: "2026-11-10T00:00:00Z",
            tag_name: "v2026.11.10",
            body,
          }),
        )
        .join("\n"),
    },
  );
  if (result.error?.code === "ENOENT") return t.skip("jq is not installed");
  assert.ifError(result.error);
  assert.equal(result.status, 0, result.stderr);
  assert.doesNotMatch(result.stdout, /situate-release:/);
  const [formatted, empty, complete, shortened] = result.stdout
    .trim()
    .split("\n")
    .map(JSON.parse);
  const notes = formatted.blocks[1].elements[0].elements;
  assert.deepEqual(
    notes.filter(({ style }) => style?.bold).map(({ text }) => text),
    ["Features", "• Chat dictation", "Changes", "• Plugins"],
  );
  assert.equal(
    notes.map(({ text }) => text).join(""),
    "Features\n\n• Chat dictation\nTranscribe on your Mac.\n\nChanges\n\n• Plugins\nKeep <@U123> & *text* literal.",
  );
  assert.equal(empty.blocks.length, 2);
  assert.equal(
    formatted.blocks.at(-1).text.text,
    "<https://github.com/example/app/releases/tag/v2026.11.10|View release on GitHub>",
  );
  assert.equal(complete.blocks[1].elements[0].elements[0].text, exact);
  assert.equal(
    complete.blocks.at(-1).text.text,
    formatted.blocks.at(-1).text.text,
  );
  assert.equal(complete.text, formatted.text);
  assert.equal(
    shortened.blocks[1].text.text,
    "Release notes shortened. <https://github.com/example/app/releases/tag/v2026.11.10|Read the full changelog on GitHub>",
  );
  assert.equal(
    shortened.blocks[2].elements[0].elements[0].text,
    `${exact.slice(0, -1)}…`,
  );
  assert.equal(
    shortened.text,
    "Situate v2026.11.10 published. Release notes shortened. Full changelog: https://github.com/example/app/releases/tag/v2026.11.10",
  );
});

test("Slack reads only verified change fragments for the published release", (t) => {
  for (const tool of ["jq", "sha256sum"]) {
    if (spawnSync(tool, ["--version"]).error?.code === "ENOENT")
      return t.skip(`${tool} is not installed`);
  }
  const script = read("slack-notify").match(
    / {10}(payload="\$RUNNER_TEMP\/slack-message\.json"\n[\s\S]*?^ {10}esac$)/m,
  )?.[1];
  assert.ok(script);
  const root = mkdtempSync(join(tmpdir(), "situate-slack-test-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
  const repository = "example/app";
  const source = "a".repeat(40);
  const tag = "v2026.11.10";
  const reason = "Refactor <@U123> & *literal*";
  const internal = JSON.stringify({ emptyReason: reason });
  const another = JSON.stringify({ emptyReason: "Test the packaging tools." });
  const visible = JSON.stringify({
    locales: { en: { entries: [{ title: "Public change" }] } },
  });
  const inputs = JSON.stringify({
    schemaVersion: 1,
    kind: "situate-release-inputs",
    source,
    tag,
    fragments: [
      { path: "changes/internal.json", sha256: sha(internal) },
      { path: "changes/another.json", sha256: sha(another) },
      { path: "changes/public.json", sha256: sha(visible) },
    ],
  });
  const marker = Buffer.from(
    JSON.stringify({
      identity: {
        repository,
        sourceRevision: source,
        tag,
        version: "2026.11.10",
        inputSha256: sha(inputs),
      },
    }),
  ).toString("base64");
  const gh = `gh() {
    case "\${@: -1}" in
      "repos/example/app/releases/12") cat "$RUNNER_TEMP/release";;
      "repos/example/app/releases/assets/13") cat "$RUNNER_TEMP/inputs";;
      "repos/example/app/contents/changes/internal.json?ref=${source}") cat "$RUNNER_TEMP/internal";;
      "repos/example/app/contents/changes/another.json?ref=${source}") cat "$RUNNER_TEMP/another";;
      "repos/example/app/contents/changes/public.json?ref=${source}") cat "$RUNNER_TEMP/public";;
      *) return 1;;
    esac
  }`;
  writeFileSync(
    join(root, "release"),
    JSON.stringify({
      id: 12,
      draft: false,
      published_at: "2026-11-10T00:00:00Z",
      tag_name: tag,
      assets: [{ id: 13, name: "release-inputs.json" }],
      body: `## Changes\n\n### Public change\n\n<!-- situate-release:${marker} -->`,
    }),
  );
  for (const [file, bytes] of Object.entries({
    inputs,
    internal,
    another,
    public: visible,
  }))
    writeFileSync(join(root, file), bytes);
  const compose = () => {
    const result = spawnSync(
      "bash",
      ["-eo", "pipefail", "-c", `${gh}\n${script}`],
      {
        encoding: "utf8",
        env: {
          ...process.env,
          KIND: "release",
          RELEASE_ID: "12",
          RUNNER_TEMP: root,
          GITHUB_REPOSITORY: repository,
          GITHUB_SERVER_URL: "https://github.com",
        },
      },
    );
    assert.ifError(result.error);
    assert.equal(result.status, 0, result.stderr);
    assert.doesNotMatch(
      result.stdout + result.stderr,
      /Refactor|packaging tools/,
    );
    return {
      payload: JSON.parse(
        readFileSync(join(root, "slack-message.json"), "utf8"),
      ),
      log: result.stdout,
    };
  };
  const { payload, log } = compose();
  assert.equal(log, "");
  assert.match(JSON.stringify(payload.blocks[1]), /Public change/);
  assert.deepEqual(payload.blocks[2].text, {
    type: "plain_text",
    text: `Internal changes without public notes\n• ${reason}\n• Test the packaging tools.`,
  });
  writeFileSync(
    join(root, "another"),
    JSON.stringify({ emptyReason: "Unverified" }),
  );
  const fallback = compose();
  assert.match(fallback.log, /reasons could not be read/);
  assert.equal(fallback.payload.blocks.length, 3);
  assert.doesNotMatch(JSON.stringify(fallback.payload), /Refactor|Unverified/);
});

test("macOS release checks verified hosting before starting release effects", () => {
  const workflow = read("release-macos");
  const hosting = job(workflow, "hosting-ready");
  assert.match(hosting, /needs: plan/);
  assert.match(hosting, /deployments: read/);
  assert.match(hosting, /run: node tools\/wait-for-hosting\.mjs --release/);
  assert.doesNotMatch(hosting, /secrets\.|contents: write/);
  assert.match(job(workflow, "create"), /needs:[\s\S]*hosting-ready,/);
});

test("creator and publisher have gated execution paths with signing scoped to build only", () => {
  const creator = job(read("release-macos"), "create");
  assert.match(creator, /app_impact == 'true'/);
  assert.match(creator, /contents: write/);
  assert.match(creator, /create-prepare/);
  assert.ok(
    creator.indexOf("prepare-release") <
      creator.indexOf("create-stage --stage build"),
  );
  for (const stage of ["inputs", "build", "qualify", "github"])
    assert.ok(creator.includes(`create-stage --stage ${stage}`));
  const build = creator
    .split("run: node tools/actions-adapter.mjs create-stage --stage build")[1]
    .split("      - run:")[0];
  assert.match(build, /APPLE_DEVELOPER_ID_P12_BASE64/);
  assert.doesNotMatch(
    creator.split("create-stage --stage build")[0],
    /APPLE_DEVELOPER_ID_P12_BASE64/,
  );
  assert.equal(
    (creator.match(/APPLE_DEVELOPER_ID_P12_BASE64:/g) ?? []).length,
    1,
  );
  assert.match(build, /APPLE_API_PRIVATE_KEY/);
  assert.match(build, /TAURI_SIGNING_PRIVATE_KEY/);
  for (const service of ["GOOGLE", "GMAIL"]) {
    const prefix = `SITUATE_${service}_TEST_CLIENT`;
    assert.match(build, new RegExp(`${prefix}_ID:.*vars\\.${prefix}_ID`));
    assert.match(
      build,
      new RegExp(`${prefix}_SECRET:.*secrets\\.${prefix}_SECRET`),
    );
    assert.equal(
      (creator.match(new RegExp(`${prefix}_SECRET:`, "g")) ?? []).length,
      1,
    );
  }
  assert.match(
    build,
    /SITUATE_POSTHOG_TOKEN: \$\{\{ vars\.SITUATE_POSTHOG_TOKEN \}\}/,
  );
  assert.match(
    read("deploy-website"),
    /SITUATE_POSTHOG_TOKEN: \$\{\{ vars\.SITUATE_POSTHOG_TOKEN \}\}/,
  );
  assert.equal((creator.match(/SITUATE_POSTHOG_TOKEN:/g) ?? []).length, 1);
  assert.match(
    build,
    /SITUATE_SYNC_SERVICE_NAMESPACE: \$\{\{ vars\.SITUATE_SYNC_SERVICE_NAMESPACE \}\}/,
  );
  assert.equal(
    (creator.match(/SITUATE_SYNC_SERVICE_NAMESPACE:/g) ?? []).length,
    2,
  );
  const afterQualification = creator
    .split("create-stage --stage qualify")[1]
    .replace(/\n {6}- id: ios-(?:build|upload)\n[\s\S]*?(?=\n {6}- |$)/g, "");
  assert.doesNotMatch(afterQualification, /APPLE_|TAURI_SIGNING/);
  for (const name of ["release-macos", "publish-macos"])
    assert.match(read(name), /actions-adapter\.mjs release-gate/);
  const publisher = read("publish-macos");
  assert.match(
    publisher,
    /PIPELINE_RELEASE_ID: \$\{\{ inputs\.release_id \}\}/,
  );
  assert.match(job(publisher, "publish"), /environment: macos-publication/);
  assert.match(publisher, /github\.repository == 'getsituate\/situate'/);
  assert.match(publisher, /github\.ref == 'refs\/heads\/main'/);
  assert.doesNotMatch(creator, /PIPELINE_REQUIRE_LATEST_MAIN/);
  assert.match(publisher, /publish-prepare --workflow publish/);
  assert.match(publisher, /publish-run --workflow publish/);
  assert.ok(
    job(publisher, "publish").includes(
      "runs-on: ${{ inputs.verify_on_macos && 'macos-latest' || 'ubuntu-24.04' }}",
    ),
  );
  assert.match(publisher, /APPLE_TEAM_ID:.*vars\.APPLE_TEAM_ID/);
  assert.doesNotMatch(
    creator.split("run: node tools/wait-for-hosting.mjs --probe")[0],
    /SITUATE_RELEASE_SSH_PRIVATE_KEY|SITUATE_RELEASE_SSH_KNOWN_HOSTS/,
  );
  const qualification = creator
    .split("create-stage --stage qualify")[1]
    .split("\n      - ")[0];
  assert.match(qualification, /SITUATE_RELEASE_SSH_PRIVATE_KEY/);
  assert.match(qualification, /SITUATE_RELEASE_SSH_KNOWN_HOSTS/);
  assert.doesNotMatch(
    qualification,
    /APPLE_API_|TAURI_SIGNING|GH_TOKEN|SSH_AUTH_SOCK/,
  );
  assert.ok(
    creator.indexOf("node tools/actions-adapter.mjs desktop") <
      creator.indexOf("create-prepare"),
  );
  assert.equal(
    (creator.match(/SITUATE_RELEASE_SSH_PRIVATE_KEY:/g) ?? []).length,
    7,
  );
  assert.equal(
    (
      publisher.match(/SITUATE_RELEASE_SSH_PRIVATE_KEY: \$\{\{ secrets\./g) ??
      []
    ).length,
    2,
  );
  assert.doesNotMatch(
    publisher,
    /releases\/latest|--release-id latest|APPLE_API_|APPLE_DEVELOPER_ID_|APPLE_MACOS_SIGNING|TAURI_SIGNING|contents: write|packages: write/,
  );
});

test("release environments use the same secret names and formats as local configuration", () => {
  for (const name of ["release-macos", "publish-macos"]) {
    const workflow = read(name);
    for (const [, target, secret] of workflow.matchAll(
      /([A-Z][A-Z_]+): \$\{\{ secrets\.([A-Z][A-Z_]+) \}\}/g,
    ))
      assert.equal(target, secret, `${name}: ${target}`);
    for (const canonical of [
      "SITUATE_RELEASE_CONFIG_JSON",
      "SITUATE_RELEASE_SSH_PRIVATE_KEY",
      "SITUATE_RELEASE_SSH_KNOWN_HOSTS",
    ])
      assert.ok(
        workflow.includes(`${canonical}: \${{ secrets.${canonical} }}`),
      );
    for (const canonical of [
      "SITUATE_RELEASE_CONFIG_SHA256",
      "WEBSITE_DEPLOY_HOST",
    ])
      assert.ok(workflow.includes(`${canonical}: \${{ vars.${canonical} }}`));
    assert.doesNotMatch(
      workflow,
      /MACOS_(?:RELEASE|PUBLICATION)_(?:CONFIGURATION|SSH|DESTINATION)/,
    );
  }
});

test("signing diagnostics use a separate trusted-main job with certificate-only credentials", () => {
  const workflow = read("diagnostics");
  assert.match(
    workflow,
    /options:\s*\[\s*coverage,\s*design,\s*visual,\s*provider,\s*signing,\s*qualification-route,\s*launch-check,?\s*\]/,
  );
  const signing = job(workflow, "signing");
  for (const guard of [
    "github.repository == 'getsituate/situate'",
    "github.ref == 'refs/heads/main'",
    "github.event_name == 'workflow_dispatch'",
    "inputs.selection == 'signing'",
  ])
    assert.ok(signing.includes(guard));
  assert.match(signing, /runs-on: macos-latest/);
  assert.match(signing, /environment: macos-release/);
  assert.match(signing, /timeout-minutes: 10/);
  assert.match(signing, /ref:.*github\.sha/);
  assert.match(
    signing,
    /run: node tools\/actions-adapter\.mjs diagnostics --lane signing/,
  );
  assert.match(signing, /DIAGNOSTIC_TARGET: native/);
  assert.match(
    signing,
    /APPLE_DEVELOPER_ID_P12_BASE64:.*secrets\.APPLE_DEVELOPER_ID_P12_BASE64/,
  );
  assert.match(
    signing,
    /APPLE_DEVELOPER_ID_P12_PASSWORD:.*secrets\.APPLE_DEVELOPER_ID_P12_PASSWORD/,
  );
  assert.match(signing, /APPLE_TEAM_ID:.*secrets\.APPLE_TEAM_ID/);
  assert.match(
    signing,
    /APPLE_MACOS_SIGNING_IDENTITY:.*secrets\.APPLE_MACOS_SIGNING_IDENTITY/,
  );
  assert.doesNotMatch(
    signing,
    /APPLE_API_|TAURI_SIGNING|GH_TOKEN|SSH|PAID_|contents: write|packages: write|create-stage|publish-run/,
  );
});

test("launch diagnostics share the release runner without preparing a build or receiving credentials", () => {
  const workflow = read("diagnostics");
  const launch = job(workflow, "launch-check");
  const native = job(workflow, "native");
  assert.match(
    native,
    /&& \(inputs\.selection == 'coverage' \|\| inputs\.selection == 'design' \|\| inputs\.selection == 'provider'\)/,
  );
  for (const guard of [
    "github.repository == 'getsituate/situate'",
    "github.ref == 'refs/heads/main'",
    "github.event_name == 'workflow_dispatch'",
    "inputs.selection == 'launch-check'",
  ])
    assert.ok(launch.includes(guard));
  const creator = job(read("release-macos"), "create");
  assert.equal(
    launch.match(/runs-on: (.+)/)?.[1],
    creator.match(/runs-on: (.+)/)?.[1],
  );
  assert.match(launch, /timeout-minutes: 5/);
  assert.match(launch, /run: node tools\/qualification-launch-check\.mjs\n/);
  assert.match(
    launch,
    /LAUNCH_CHECK_PUBLISHED_DMG: \$\{\{ inputs\.launch_published_dmg \}\}/,
  );
  assert.match(
    workflow,
    /launch_published_dmg:\s+description:[^\n]+\s+type: boolean\s+default: false/,
  );
  assert.doesNotMatch(
    launch,
    /environment:|secrets\.|GH_TOKEN|prepare-release|create-stage|publish-run|: write/,
  );
});

test("qualification route diagnostics use protected hosted dispatch and only SSH/configuration credentials", () => {
  const workflow = read("diagnostics");
  const route = job(workflow, "qualification-route");
  for (const guard of [
    "github.repository == 'getsituate/situate'",
    "github.ref == 'refs/heads/main'",
    "github.event_name == 'workflow_dispatch'",
    "inputs.selection == 'qualification-route'",
  ])
    assert(route.includes(guard));
  assert.match(route, /runs-on: macos-latest/);
  assert.match(route, /environment: macos-release/);
  assert.match(route, /timeout-minutes: 10/);
  assert.match(route, /ref:.*github\.sha/);
  assert.match(route, /diagnostics --lane qualification-route/);
  for (const name of [
    "SITUATE_RELEASE_CONFIG_JSON",
    "SITUATE_RELEASE_SSH_PRIVATE_KEY",
    "SITUATE_RELEASE_SSH_KNOWN_HOSTS",
  ])
    assert(route.includes(`secrets.${name}`));
  assert.doesNotMatch(
    route,
    /APPLE_|TAURI_SIGNING|GH_TOKEN|PAID_|contents: write|packages: write|create-stage|publish-run/,
  );
});
