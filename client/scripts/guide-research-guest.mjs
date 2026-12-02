import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { mkdir, readFile, stat, writeFile } from "node:fs/promises";
import { homedir } from "node:os";
import { basename, dirname, join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { promisify } from "node:util";
import { PINNED_AGENT_MODEL } from "./agent-e2e-provider.mjs";
import { startFinalArtifactProvider } from "./final-artifact-journeys.mjs";
import { captureGuestProfile } from "./guide-capture-profile.mjs";
import {
  createResearchProvider,
  queries,
  researchPrompt,
} from "./guide-research-provider.mjs";
import { requireNativeDesktop } from "./native-desktop-session.mjs";
import {
  accessibilityScript,
  accessibilityFailureCode,
} from "./qualification-accessibility.mjs";
import { captureScreenshot } from "./screenshot-native.mjs";

const root = process.cwd();
const owner = join(dirname(root), ".native-vm-owners", basename(root));
assert(
  process.platform === "darwin" &&
    dirname(root) === join(homedir(), ".situate-test-runs") &&
    /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/u.test(basename(root)) &&
    (await readFile(join(owner, ".native-vm-state"), "utf8")) === "running",
  "Run guide capture through the owned macOS VM supervisor",
);
const controller = new AbortController();
for (const name of ["SIGINT", "SIGTERM", "SIGHUP"])
  process.on(name, () =>
    controller.abort(new Error("Guide capture cancelled")),
  );
const { signal } = controller;
const execute = promisify(execFile);
const run = async (command, args, options = {}) =>
  (
    await execute(command, args, {
      timeout: 15_000,
      encoding: "utf8",
      signal,
      ...options,
    })
  ).stdout.trim();
const ax = (script) => run("/usr/bin/osascript", ["-e", script]);
async function securityAgentHasWindow() {
  const count = await ax(`tell application "System Events"
if not (exists application process "SecurityAgent") then return 0
return count of windows of application process "SecurityAgent"
end tell`).catch(() => undefined);
  return count === undefined ? undefined : Number(count) > 0;
}
const app = join(root, "Situate.app");
const executable = join(app, "Contents/MacOS/situate-client");
const profile = captureGuestProfile({
  home: homedir(),
  root,
  owner,
  uid: process.getuid(),
});
const workspace = "Balcony research";
const parent = join(root, "workspaces");
const window = `${workspace} — Situate`;
const artifacts = join(root, "artifacts");
await mkdir(artifacts, { mode: 0o700 });
const writeArtifact = (name, value) =>
  writeFile(join(artifacts, name), JSON.stringify(value, null, 2) + "\n", {
    mode: 0o600,
    flag: "wx",
  });
const research = createResearchProvider();
let pid, provider, launchAttempted;
let phase = "verify_release";
async function waitFor(label, check, ms = 18_000) {
  const deadline = Date.now() + ms;
  do {
    signal.throwIfAborted();
    if (research.failure) throw new Error(research.failure);
    const result = await check();
    if (result) return result;
    await delay(350, undefined, { signal });
  } while (Date.now() < deadline);
  throw new Error(`Timed out: ${label}`);
}
function runAction(action) {
  return ax(accessibilityScript(pid, action));
}
async function tryAction(action) {
  try {
    const response = await runAction(action);
    if (action.navigation && response === "reveal") {
      await runAction({
        click: { ...action.navigation, name: "Open navigation" },
      });
      return false;
    }
    return !action.navigation || response === "visible";
  } catch (error) {
    const details = error.stderr ?? "";
    if (/\(-(1743|1719)\)|not allowed assistive access/u.test(details))
      throw new Error(
        "Guest needs Accessibility and Automation access to System Events for its capture runner",
      );
    const code = accessibilityFailureCode({ cause: { message: details } });
    if (code === "ax_target_ambiguous") throw new Error(code);
    return false;
  }
}
const target = (name, role = "AXButton", inWorkspace = false) => ({
  name,
  role,
  ...(inWorkspace ? { window } : {}),
});
const action = (kind, item, ms) =>
  waitFor(`${kind} ${item.name}`, () => tryAction({ [kind]: item }), ms);
const click = (name, role, inWorkspace) =>
  action("click", target(name, role, inWorkspace));
const key = (key, modifiers = []) => runAction({ key: { key, modifiers } });
async function fill(name, value, role = "AXTextField") {
  await action("focus", target(name, role));
  await key("a", ["command"]);
  await runAction({ type: value });
}
async function appPids(options) {
  const rows = await run("/bin/ps", ["-axo", "pid=,comm="], options);
  return rows.split("\n").flatMap((line) => {
    const match = /^\s*(\d+)\s+(.*)$/u.exec(line);
    return match?.[2] === executable ? [Number(match[1])] : [];
  });
}
async function requireSituateStopped(options) {
  const count = await run(
    "/usr/bin/osascript",
    [
      "-l",
      "JavaScript",
      "-e",
      'ObjC.import("AppKit"); $.NSRunningApplication.runningApplicationsWithBundleIdentifier("com.getsituate.app").count',
    ],
    options,
  );
  assert.equal(
    count,
    "0",
    "Quit the existing Situate app in the VM before switching the capture profile",
  );
}
async function windowElements() {
  const result = await ax(`set capturedEntries to ""
tell application "System Events"
set p to first application process whose unix id is ${pid}
tell p
set entries to {}
repeat with w in windows
set entries to entries & (entire contents of (contents of w))
end repeat
repeat with itemRef in entries
set e to contents of itemRef
set elementRole to ""
set elementName to ""
set elementDescription to ""
try
set elementRole to role of e as text
end try
try
set elementName to name of e as text
end try
try
set elementDescription to description of e as text
end try
set capturedEntries to capturedEntries & elementRole & (ASCII character 9) & elementName & (ASCII character 9) & elementDescription & (ASCII character 10)
end repeat
end tell
end tell
return capturedEntries`);
  return result.split("\n").map((row) => row.split("\t"));
}

try {
  requireNativeDesktop();
  assert.equal(
    (await stat("/dev/console")).uid,
    process.getuid(),
    "The configured guest account must own the active desktop",
  );
  await run("/usr/bin/tar", ["-xzf", "release.tar.gz"]);
  await run(
    "/usr/bin/codesign",
    [
      "--verify",
      "--deep",
      "--strict",
      `-R=identifier "com.getsituate.app" and anchor apple generic and certificate leaf[subject.OU] = "W437VD5GP5" and certificate leaf[field.1.2.840.113635.100.6.1.13] exists`,
      app,
    ],
    { timeout: 60_000 },
  );
  const version = await run("/usr/bin/plutil", [
    "-extract",
    "CFBundleShortVersionString",
    "raw",
    join(app, "Contents/Info.plist"),
  ]);
  assert.equal(version, "2026.12.3");
  phase = "prepare_guest_profile";
  await requireSituateStopped();
  await run("/usr/bin/security", ["default-keychain", "-d", "user"]).catch(
    (error) => {
      signal.throwIfAborted();
      throw new Error("The guest account needs a default macOS Keychain", {
        cause: error,
      });
    },
  );
  await profile.stage();
  const data = profile.data;
  await mkdir(data, { mode: 0o700, recursive: true });
  const analytics = { enabled: false, installation_id: null, last_day: null };
  const analyticsPath = join(data, "analytics-v1.json");
  await writeFile(analyticsPath, JSON.stringify(analytics), {
    mode: 0o600,
    flag: "wx",
  });
  await mkdir(parent, { mode: 0o700 });
  provider = await startFinalArtifactProvider({
    signal,
    respond: research.respond,
    listModels: false,
  });
  phase = "launch_signed_release";
  signal.throwIfAborted();
  launchAttempted = true;
  await run("/usr/bin/open", ["-n", app, "--args", "-AppleLanguages", "(en)"]);
  pid = await waitFor("signed Situate process", async () => {
    const pids = await appPids();
    assert(pids.length <= 1, "Multiple owned release processes");
    return pids[0];
  });
  console.log(`Signed English Situate ${version} started in the VM.`);
  phase = "create_workspace";
  await click("Create a workspace Start fresh in a new folder on this device.");
  await click("Skip intro");
  await fill("Workspace name", workspace);
  await click("Choose…");
  await key("g", ["command", "shift"]);
  await waitFor("folder path field", () => tryAction({ folderField: true }));
  await runAction({ type: parent });
  await runAction({ folderField: parent });
  await key("return");
  await click("Open");
  await click("Create workspace");
  phase = "save_provider";
  await click("OpenAI-compatible server");
  await fill("OpenAI-compatible endpoint", provider.baseUrl);
  await fill("API key or token (optional)", provider.token);
  await click(
    "I understand and want to use this HTTP destination.",
    "AXCheckBox",
  );
  await click("Save AI access");
  const model = target("Model", "AXPopUpButton", true);
  const dismiss = target("Dismiss", "AXButton", true);
  let requestedConsent = false;
  await waitFor(
    "provider save and model selection (check the guest for a macOS consent prompt if blocked)",
    async () => {
      if (await securityAgentHasWindow()) {
        if (!requestedConsent) {
          console.log(
            "Complete the macOS Keychain prompt in the disposable guest account.",
          );
          requestedConsent = true;
        }
        return false;
      }
      if (await tryAction({ assert: model })) return true;
      if (
        (await windowElements()).some((row) =>
          row.includes(
            "The saved chat model is unavailable or could not be read. Choose a model again.",
          ),
        )
      )
        await tryAction({ click: dismiss });
      return false;
    },
    90_000,
  );
  assert(
    (await stat(join(data, "provider-credentials"))).isDirectory(),
    "The provider did not use the owned app profile",
  );
  console.log("Loopback provider saved.", provider.report());
  phase = "select_manual_model";
  await action("click", model);
  await fill("Model ID", PINNED_AGENT_MODEL);
  await click("Use model ID");
  phase = "check_model_access";
  await click("Check and continue");
  await waitFor("loopback model access check", () => {
    const report = provider.report();
    assert(
      !report.failed,
      "Loopback provider rejected the model access request",
    );
    return report.requests > 0;
  });
  phase = "complete_onboarding";
  await click("Start without bringing existing content", "AXCheckBox");
  await fill(
    "Anything else Situate should know?",
    "[e2e:onboarding-method] Review tasks each Friday.",
    "AXTextArea",
  );
  await click("Start setting up my workspace");
  await click("Adopt working method");
  await click("Finish setup");
  await action("navigation", target("New chat", "AXButton", true));
  await click("New chat", "AXButton", true);
  phase = "public_search_and_fetch";
  await fill("Message", researchPrompt, "AXTextArea");
  await click("Send message", "AXButton", true);
  await waitFor(
    "two live searches, two verified manufacturer pages and answer",
    () => research.evidence.answer,
    150_000,
  );
  phase = "capture_answer";
  for (const page of research.evidence.pages)
    await action("assert", target(`${page.name} — IKEA UK`, "AXLink", true));
  await action("assert", target(research.evidence.fit, "AXStaticText", true));
  assert.deepEqual(
    JSON.parse(await readFile(analyticsPath, "utf8")),
    analytics,
  );
  const pane = await stat(join(parent, workspace, ".situate"));
  assert(
    pane.isDirectory(),
    "Synthetic workspace was not created under the owned root",
  );
  const screenshot = (name) =>
    captureScreenshot({
      root: join(root, "client"),
      pid,
      output: join(artifacts, name),
      signal,
    });
  await screenshot("answer.png");
  phase = "capture_search_history";
  const durationLabel = (label) =>
    /^(?:Work history|Completed|less than 1 sec|(?:\d+ min )?\d+ sec)$/u.test(
      label,
    );
  const historyLabel = await waitFor("work history disclosure", async () => {
    const labels = (await windowElements())
      .filter(([role]) => role === "AXButton")
      .flatMap(([, ...labels]) => labels.find(durationLabel) ?? []);
    assert(labels.length <= 1, "Work history disclosure is ambiguous");
    return labels[0];
  });
  await click(historyLabel, "AXButton", true);
  const searchGroup = await waitFor("public search group", async () => {
    const candidates = (await windowElements()).filter(
      ([role, ...labels]) =>
        ["AXDisclosureTriangle", "AXButton"].includes(role) &&
        labels.includes("Searched 2 sources"),
    );
    assert(candidates.length <= 1, "Public search group is ambiguous");
    return candidates[0];
  });
  await click("Searched 2 sources", searchGroup[0], true);
  for (const query of queries)
    await action("assert", target(query, "AXStaticText", true));
  await screenshot("search-history.png");
  await writeArtifact("evidence.json", {
    version,
    locale: "en",
    ...research.evidence,
  });
} catch (error) {
  const keychainPromptVisible =
    phase === "save_provider" && !signal.aborted
      ? await securityAgentHasWindow()
      : undefined;
  const detail = keychainPromptVisible
    ? "macOS SecurityAgent has a window open. Complete the Keychain prompt in the disposable guest account."
    : error.message;
  console.error(`${phase}: ${detail}`);
  let elements;
  if (pid && !signal.aborted)
    try {
      elements = await windowElements();
    } catch {
      /* The app or Accessibility may be unavailable. */
    }
  await writeArtifact("diagnostic.json", {
    phase,
    error: detail,
    keychainPromptVisible,
    fixture: provider?.report(),
    searches: research.evidence.searches,
    pages: research.evidence.pages,
    elements,
  });
  process.exitCode = 1;
} finally {
  const cleanup = { signal: undefined };
  try {
    await provider?.close();
  } finally {
    if (launchAttempted) {
      const pids = await appPids(cleanup);
      assert(
        pid || pids.length,
        "Signed release launch could not be confirmed",
      );
      for (const owned of pids) process.kill(owned, "SIGTERM");
      for (
        let attempt = 0;
        attempt < 30 && (await appPids(cleanup)).length;
        attempt++
      )
        await delay(200);
      assert.deepEqual(
        await appPids(cleanup),
        [],
        "Owned release is still running",
      );
      await requireSituateStopped(cleanup);
    }
    if (await profile.restore()) console.log("Guest Situate profile restored.");
  }
}
