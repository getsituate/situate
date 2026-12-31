import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import os from "node:os";
import fs from "node:fs";
import { join } from "node:path";
import dns from "node:dns/promises";
import https from "node:https";
import childProcess from "node:child_process";
import { createHash } from "node:crypto";
import { syncBuiltinESMExports } from "node:module";
import { Readable } from "node:stream";
import { test } from "node:test";
import { qualificationFixture } from "../../tools/release-qualification-fixture.mjs";
import { createQualificationProcess } from "./final-artifact-process.mjs";
import { upgradeWorkspaceJourney } from "./upgrade-workspace-journey.mjs";
import {
  accessibilityFailureCode,
  accessibilityScript,
  checkAccessibilityAction,
  captureQualificationDeviceState,
  qualifyPredecessorUpdate,
  createFinalArtifactQualificationHost,
  isOwnedTranslocatedExecutable,
  validateFinalArtifactConfiguration,
  verifyQualificationFeed,
} from "./final-artifact-qualification.mjs";

test("only the original executable on its read-only App Translocation mount is owned", () => {
  const installed = "/Users/runner/situate-fixture/Situate.app";
  const mountpoint =
    "/private/var/folders/aa/bb/T/AppTranslocation/12345678-1234-5678-aaaa-123456789abc";
  const executable = `${mountpoint}/d/Situate.app/Contents/MacOS/situate-client`;
  const mount = `${installed} on ${mountpoint} (nullfs, local, read-only, nobrowse)`;
  const stat = (path) => ({
    isFile: () => true,
    ino: 123n,
    dev: path === executable ? 2n : 1n,
  });
  assert.equal(
    isOwnedTranslocatedExecutable(executable, installed, mount, stat),
    true,
  );
  for (const other of [
    mount.replace(installed, "/other/Situate.app"),
    mount.replace("read-only", "read-write"),
    `${mount}\n${mount}`,
  ])
    assert.equal(
      isOwnedTranslocatedExecutable(executable, installed, other, stat),
      false,
    );
  assert.equal(
    isOwnedTranslocatedExecutable(executable, installed, mount, (path) => ({
      ...stat(path),
      ino: path === executable ? 456n : 123n,
    })),
    false,
  );
  assert.equal(
    isOwnedTranslocatedExecutable(
      executable.replace("/AppTranslocation/", "/Other/"),
      installed,
      mount,
      stat,
    ),
    false,
  );
});

test("accessibility assertions can remain pending but native deadlines stop polling", async () => {
  let calls = 0;
  const execute = createQualificationProcess({
    execute: async () => {
      if (++calls === 1) throw new Error("Synthetic window not present");
      return "";
    },
  });
  const action = { windows: 1 };
  assert.equal(await checkAccessibilityAction(123, action, { execute }), false);
  assert.equal(await checkAccessibilityAction(123, action, { execute }), true);
  const timed = createQualificationProcess({
    execute: async () => "",
    deadline: () => AbortSignal.abort(),
  });
  await assert.rejects(
    checkAccessibilityAction(123, action, { execute: timed }),
    (error) => error.qualificationStatus === "timeout",
  );
  const failed = createQualificationProcess({
    execute: async () => {
      throw new Error("Synthetic command failure");
    },
  });
  await assert.rejects(
    checkAccessibilityAction(
      123,
      { focus: { role: "AXTextArea", name: "Message" } },
      { execute: failed },
    ),
    (error) => error.qualificationStatus === "nonzero",
  );
});

test("window text assertions require an exact match from the native AX query", async () => {
  const action = {
    assert: {
      role: "AXStaticText",
      name: "Updated the note.",
      window: "Fixture — Situate",
    },
  };
  for (const [output, expected] of [
    ["unmatched", false],
    ["matched", true],
  ]) {
    const execute = createQualificationProcess({
      execute: async (command, args) => {
        assert.equal(command, "/usr/bin/swift");
        assert.match(args[0], /\/qualification-ax-text\.swift$/);
        assert.deepEqual(args.slice(1), [
          "123",
          "Updated the note.",
          "Fixture — Situate",
        ]);
        return output;
      },
    });
    assert.equal(
      await checkAccessibilityAction(123, action, { execute }),
      expected,
    );
  }
  const observations = ["temporarily-unavailable", "matched"];
  const pending = [];
  const execute = async () => observations.shift();
  assert.equal(
    await checkAccessibilityAction(123, action, {
      execute,
      pending: (observation) => pending.push(observation),
    }),
    false,
  );
  assert.deepEqual(pending, [{ accessibilityObservation: "ax_unavailable" }]);
  assert.equal(await checkAccessibilityAction(123, action, { execute }), true);
  await assert.rejects(
    checkAccessibilityAction(123, action, {
      execute: async () => "blocked-AXWindows--25211",
    }),
    /Native text observation unavailable/,
  );
});

test("workspace navigation opens the compact drawer once and leaves a visible sidebar alone", async () => {
  const action = {
    navigation: {
      role: "AXButton",
      name: "New chat",
      window: "Fixture — Situate",
    },
  };
  for (const [state, ready, presses] of [
    ["pending", false, 0],
    ["visible", true, 0],
    ["reveal", true, 1],
  ]) {
    const calls = [];
    const execute = async (command, [mode, script]) => {
      assert.equal(command, "osascript");
      assert.equal(mode, "-e");
      assert.match(script, /unix id is 123/);
      assert.match(script, /windows whose name is "Fixture — Situate"/);
      calls.push(script);
      return calls.length === 1 ? state : "";
    };
    assert.equal(
      await checkAccessibilityAction(123, action, { execute }),
      ready,
    );
    assert.equal(calls.length, 1 + presses);
    assert.doesNotMatch(calls[0], /AXPress/);
    assert.match(calls[0], /targetCount > 1 then error/);
    if (presses) {
      assert.match(
        calls[1],
        /role of candidate is "AXButton" and \(name of candidate is "Open navigation"/,
      );
      assert.match(calls[1], /count of matches is not 1/);
      assert.match(calls[1], /AXPress/);
    }
  }
  await assert.rejects(
    checkAccessibilityAction(123, action, { execute: async () => "unknown" }),
    /Workspace navigation state is unknown/,
  );
});

export function responseRequest(responses, calls = []) {
  return (url, options, callback) => {
    calls.push({ url: String(url), options });
    const request = new EventEmitter();
    request.destroy = (error) => request.emit("error", error);
    queueMicrotask(() => {
      const next = responses.shift();
      if (next instanceof Error) request.emit("error", next);
      else {
        const response = Readable.from([Buffer.from(next.body)]);
        response.statusCode = next.status ?? 200;
        callback(response);
      }
    });
    return request;
  };
}

test("native accessibility actions target owned PIDs and exact unique roles/names", () => {
  const script = accessibilityScript(1234, {
    click: { role: "AXButton", name: 'Install "and" restart' },
  });
  assert.match(script, /unix id is 1234/);
  assert.match(script, /count of matches is not 1/);
  assert.match(script, /AXPress/);
  assert.match(script, /Install \\"and\\" restart/);
  assert.throws(() => accessibilityScript(0, { type: "synthetic" }), /PID/);
  assert.throws(
    () => accessibilityScript(123, { shell: "echo fake" }),
    /Unsupported/,
  );
  assert.throws(
    () =>
      accessibilityScript(123, {
        assert: { role: "AXUnknown", name: "anything" },
      }),
    /Invalid accessibility target/,
  );
});

test("the folder path shortcut waits for the owned picker and does not retry an uncertain keypress", async () => {
  const action = { openFolderPath: true };
  const script = accessibilityScript(1234, action);
  assert.match(script, /unix id is 1234/);
  const picker = script.indexOf(
    'subrole of front window is not "AXDialog" then return "pending"',
  );
  const shortcut = script.indexOf(
    'keystroke "g" using {command down, shift down}',
  );
  assert.ok(picker >= 0 && picker < shortcut);
  const pending = [];
  assert.equal(
    await checkAccessibilityAction(1234, action, {
      execute: async () => "pending",
      pending: (observation) => pending.push(observation),
    }),
    false,
  );
  assert.deepEqual(pending, [
    { accessibilityObservation: "ax_window_unavailable" },
  ]);
  assert.equal(
    await checkAccessibilityAction(1234, action, {
      execute: async () => "sent",
    }),
    true,
  );
  const failure = new Error("Uncertain shortcut delivery");
  await assert.rejects(
    checkAccessibilityAction(1234, action, {
      execute: async () => {
        throw failure;
      },
    }),
    (error) => error === failure,
  );
});

test("folder path input requires the owned picker and exact focused field value", () => {
  const script = accessibilityScript(1234, {
    folderField: "/fixture/workspace",
  });
  assert.match(script, /unix id is 1234/);
  assert.match(script, /windows whose subrole is "AXDialog"/);
  assert.match(script, /AXFocusedUIElement/);
  assert.match(script, /value of field is not "\/fixture\/workspace"/);
  assert.doesNotMatch(script, /keystroke|AXPress/);
  assert.throws(
    () => accessibilityScript(1234, { folderField: false }),
    /Invalid folder picker assertion/,
  );
});

test("native configuration cannot substitute booleans for actual route and journey plans", () => {
  assert.throws(
    () => validateFinalArtifactConfiguration({}),
    /trusted ephemeral host/,
  );
  assert.throws(
    () =>
      validateFinalArtifactConfiguration({
        account: {
          mode: "ephemeral-host",
          uid: 501,
          name: "runner",
          home: "/synthetic",
        },
        routing: { isolatedRouting: true },
      }),
    /Invalid URL/,
  );
});

test("normal HTTPS qualification verifies candidate feed and exact downloaded updater for both architectures", async (t) => {
  const { manifest, artifact } = qualificationFixture(t);
  const feed = {
    version: manifest.version,
    platforms: Object.fromEntries(
      ["darwin-aarch64", "darwin-x86_64"].map((target) => [
        target,
        {
          url: "https://example.com/releases/candidate.app.tar.gz",
          signature: artifact.updater.signature,
        },
      ]),
    ),
  };
  const calls = [];
  const request = responseRequest(
    [
      { body: JSON.stringify(feed) },
      { body: "synthetic updater archive" },
      { body: "synthetic updater archive" },
    ],
    calls,
  );
  assert.equal(
    await verifyQualificationFeed(
      artifact.buildConfiguration.endpoint,
      manifest,
      { request },
    ),
    true,
  );
  assert.equal(calls.length, 3);
  assert.ok(
    calls.every(
      (call) =>
        call.options.rejectUnauthorized === true &&
        !call.options.lookup &&
        call.url.startsWith("https://example.com/"),
    ),
  );
});

test("HTTPS qualification fails wrong version, mutated downloads, TLS errors and origin changes", async (t) => {
  const { manifest, artifact } = qualificationFixture(t);
  const platform = {
    url: "https://example.com/candidate",
    signature: artifact.updater.signature,
  };
  const feed = {
    version: manifest.version,
    platforms: { "darwin-aarch64": platform, "darwin-x86_64": platform },
  };
  await assert.rejects(
    verifyQualificationFeed(artifact.buildConfiguration.endpoint, manifest, {
      request: responseRequest([
        { body: JSON.stringify({ ...feed, version: "0.1.5" }) },
      ]),
    }),
    /different version/,
  );
  await assert.rejects(
    verifyQualificationFeed(artifact.buildConfiguration.endpoint, manifest, {
      request: responseRequest([
        { body: JSON.stringify(feed) },
        { body: "modified" },
      ]),
    }),
    /differs from the sealed/,
  );
  await assert.rejects(
    verifyQualificationFeed(artifact.buildConfiguration.endpoint, manifest, {
      request: responseRequest([new Error("certificate rejected")]),
    }),
    /certificate rejected/,
  );
  const changed = structuredClone(feed);
  changed.platforms["darwin-aarch64"].url = "http://example.com/candidate";
  await assert.rejects(
    verifyQualificationFeed(artifact.buildConfiguration.endpoint, manifest, {
      request: responseRequest([{ body: JSON.stringify(changed) }]),
    }),
    /retain production HTTPS origin/,
  );
});

test("native preparation binds both live public updater signatures and version to the configured predecessor", async (t) => {
  for (const fault of [
    "matching",
    "version",
    "arm-signature",
    "intel-signature",
  ])
    await t.test(fault, async (subtest) => {
      const { directory, manifest, artifact } = qualificationFixture(subtest);
      const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
      const identity = JSON.stringify({ operationId: "synthetic-operation" });
      const feed = {
        version: manifest.version,
        platforms: Object.fromEntries(
          ["darwin-aarch64", "darwin-x86_64"].map((target) => [
            target,
            { signature: artifact.updater.signature },
          ]),
        ),
      };
      if (fault === "version") feed.version = "2026.11.2";
      if (fault === "arm-signature")
        feed.platforms["darwin-aarch64"].signature = "ZGlmZmVyZW50";
      if (fault === "intel-signature")
        feed.platforms["darwin-x86_64"].signature = "ZGlmZmVyZW50";
      const publicFeed = JSON.stringify(feed);
      const calls = [];
      const request = responseRequest(
        [
          { body: identity },
          { status: 404, body: "" },
          { body: publicFeed },
          { status: 503, body: "" },
        ],
        calls,
      );
      const platform = Object.getOwnPropertyDescriptor(process, "platform");
      subtest.after(() => {
        subtest.mock.restoreAll();
        syncBuiltinESMExports();
        Object.defineProperty(process, "platform", platform);
      });
      Object.defineProperty(process, "platform", {
        ...platform,
        value: "darwin",
      });
      subtest.mock.method(os, "userInfo", () => ({
        uid: 501,
        username: "runner",
      }));
      subtest.mock.method(os, "homedir", () => directory);
      const lstat = fs.lstatSync;
      subtest.mock.method(fs, "lstatSync", (path, ...args) => {
        const stat = lstat(path, ...args);
        return path === fs.realpathSync(directory)
          ? Object.assign(stat, { uid: 501 })
          : stat;
      });
      subtest.mock.method(childProcess, "spawnSync", () => ({
        status: 0,
        stdout: '"IOConsoleLocked" = No\n',
      }));
      const lookup = subtest.mock.method(dns, "lookup", async () => [
        { address: "127.0.0.1" },
      ]);
      subtest.mock.method(https, "get", request);
      syncBuiltinESMExports();
      assert.equal((await import("node:dns/promises")).lookup, lookup);
      const assertion = {
        assert: { role: "AXStaticText", name: "Synthetic state" },
      };
      const host = createFinalArtifactQualificationHost(
        {
          account: {
            mode: "ephemeral-host",
            uid: 501,
            name: "runner",
            home: directory,
          },
          runnerImage: "synthetic-test-image",
          predecessor: { directory, manifest },
          routing: {
            endpoint: artifact.buildConfiguration.endpoint,
            privateAddress: "127.0.0.1",
            publicAddress: "93.184.215.14",
            interface: "lo0",
            identityPath: "/private-qualification/identity.json",
            identitySha256: sha(identity),
            publicFeedSha256: sha(publicFeed),
            operationId: "synthetic-operation",
          },
          journeys: Object.fromEntries(
            ["workspace", "onboarding", "plugins"].map((name) => [
              name,
              {
                actions: [assertion],
                reopen: [assertion],
                files: [
                  { path: "workspace/synthetic.md", sha256: "a".repeat(64) },
                ],
              },
            ]),
          ),
          lifecycle: Object.fromEntries(
            [
              "multiwindow",
              "unsavedCancellation",
              "replacement",
              "relaunch",
              "recovery",
            ].map((name) => [
              name,
              { before: [assertion], actions: [assertion], after: [assertion] },
            ]),
          ),
          updateActions: [
            { click: { role: "AXButton", name: "Install and restart" } },
          ],
        },
        {
          environment: { PATH: "/synthetic" },
          execute: async (command) => {
            if (command === "osascript") return "[]";
            if (command === "route") return "interface: lo0\n";
            assert.fail(
              "predecessor identity must be checked before installing or launching an app",
            );
          },
        },
      );
      await assert.rejects(
        host.prepare({ manifest }),
        fault === "matching"
          ? /HTTPS response was not successful/
          : /host-channel predecessor differs/,
      );
      assert.equal(calls.length, fault === "matching" ? 4 : 3);
    });
});

test("A authors update state before replacement, then B asserts it before and after restart", async () => {
  const calls = [];
  let version = "B";
  let retained;
  await qualifyPredecessorUpdate({
    install: async () => {
      calls.push("install A");
      version = "A";
    },
    author: async () => {
      assert.equal(version, "A");
      retained = "A-authored";
      calls.push("author A");
    },
    report: () => ({ requests: 12 }),
    update: async () => {
      assert.equal(retained, "A-authored");
      calls.push("production updater");
      version = "B";
    },
    reopen: async (report) => {
      assert.equal(version, "B");
      assert.equal(report.requests, 12);
      calls.push("B product/files/no replay");
    },
    restart: async () => {
      calls.push("restart B");
    },
  });
  assert.deepEqual(calls, [
    "install A",
    "author A",
    "production updater",
    "B product/files/no replay",
    "restart B",
    "B product/files/no replay",
  ]);
});

test("failed post-update product assertions fail qualification before restart", async () => {
  let restarted = false;
  await assert.rejects(
    qualifyPredecessorUpdate({
      install: async () => {},
      author: async () => {},
      report: () => ({ requests: 4 }),
      update: async () => {},
      reopen: async () => {
        throw new Error("draft missing");
      },
      restart: async () => {
        restarted = true;
      },
    }),
    /draft missing/,
  );
  assert.equal(restarted, false);
});

test("the upgrade journey finishes the draft before dismissing its save error", async () => {
  const steps = [];
  const diskChecks = [];
  const unavailable = new Error("No update in this fixture");
  const journey = upgradeWorkspaceJourney({
    actions: async (batch) => {
      if (batch.some(({ assert }) => assert?.name === "Update available"))
        throw unavailable;
      steps.push(...batch);
    },
    verify: async (text) => diskChecks.push(text),
    writable: async () => {},
  });
  const window = "Upgrade workspace — Situate";
  const editor = { role: "AXTextArea", name: "Markdown source", window };
  const dismiss = { role: "AXButton", name: "Dismiss", window };
  const saved =
    "# Field notes\n\nStation A: light rain.\n\nStation B: clear.\n";
  const draft = `${saved}\nUnsaved cancellation marker\n`;
  await assert.rejects(journey.update(), (error) => error === unavailable);
  assert.deepEqual(steps, [
    { focus: editor },
    { replaceText: { ...editor, value: draft } },
    {
      assert: {
        role: "AXStaticText",
        name: "Action could not be completed",
        window,
      },
    },
    { assert: dismiss },
    { click: dismiss },
    { assert: { ...editor, value: draft } },
    { assert: { role: "AXStaticText", name: "Not saved", window } },
  ]);
  assert.deepEqual(diskChecks, [saved]);
});

test("a failed Cancel lookup reports the exact step and restores workspace writes", async () => {
  const events = [];
  const writable = [];
  const error = new Error("Synthetic accessibility failure");
  const journey = upgradeWorkspaceJourney({
    actions: async (steps) => {
      if (steps.some(({ assert }) => assert?.name === "Cancel")) throw error;
      assert.ok(!steps.some(({ click }) => click?.name === "Cancel"));
    },
    progress: (event) => events.push(event),
    verify: async () => {},
    writable: async (enabled) => writable.push(enabled),
  });
  await assert.rejects(journey.update(), (actual) => actual === error);
  assert.deepEqual(events.slice(-3), [
    "observe_unsaved_dialog:completed",
    "find_cancel:started",
    "find_cancel:failed",
  ]);
  assert.deepEqual(writable, [false, true]);
});

test("accessibility diagnostics distinguish missing, ambiguous and unrelated errors without returning native text", () => {
  for (const [message, expected] of [
    [
      "osascript failed (1).\n87:90: execution error: Accessibility target must be unique: 0 (-2700)",
      "ax_target_missing",
    ],
    [
      "osascript failed (1).\n87:90: execution error: Accessibility target must be unique: 2 (-2700)",
      "ax_target_ambiguous",
    ],
    [
      "osascript failed (1).\n87:90: execution error: Accessibility control is disabled (-2700)",
      "ax_target_disabled",
    ],
    [
      "osascript failed (1).\nprivate process or path information",
      "ax_unavailable",
    ],
  ])
    assert.equal(
      accessibilityFailureCode(
        new Error("Native command failed", {
          cause: new Error(message),
        }),
      ),
      expected,
    );
});

test("AX entry, window assertions and chords reject unreviewed roles and keys", () => {
  assert.match(
    accessibilityScript(123, {
      focus: {
        role: "AXTextArea",
        name: "Message",
        window: "Qualification — Situate",
      },
    }),
    /AXFocused/,
  );
  assert.match(
    accessibilityScript(123, {
      assert: { role: "AXTextArea", name: "Message", value: "retained" },
    }),
    /Accessibility value differs/,
  );
  assert.match(
    accessibilityScript(123, { windows: 2 }),
    /count of windows is not 2/,
  );
  assert.match(
    accessibilityScript(123, {
      key: { key: "g", modifiers: ["command", "shift"] },
    }),
    /command down, shift down/,
  );
  assert.match(
    accessibilityScript(123, { key: { key: "down", modifiers: [] } }),
    /key code 125/,
  );
  assert.match(
    accessibilityScript(123, {
      focus: { role: "AXComboBox", name: "Model", window: "Qualification" },
    }),
    /role of candidate is "AXComboBox"[\s\S]*AXFocused/,
  );
  const editor = {
    role: "AXTextArea",
    name: "Markdown source",
    window: "Qualification",
  };
  const replacement = accessibilityScript(123, {
    replaceText: { ...editor, value: 'Draft "quoted"\nNext line' },
  });
  assert.match(replacement, /count of matches is not 1/);
  assert.ok(
    replacement.includes(
      String.raw`set value of attribute "AXValue" of item 1 of matches to "Draft \"quoted\"\nNext line"`,
    ),
  );
  for (const action of [
    { replaceText: { ...editor, role: "AXTextField", value: "Draft" } },
    { replaceText: { ...editor, window: undefined, value: "Draft" } },
    { replaceText: { ...editor, value: "x".repeat(16385) } },
    { windows: 0 },
    { key: { key: "r", modifiers: ["command"] } },
    { key: { key: "g", modifiers: ["option"] } },
    { openFolderPath: false },
    { focus: { role: "AXWebArea", name: "anything" } },
  ])
    assert.throws(() => accessibilityScript(123, action));
});

function deviceStateFixture(t) {
  const home = fs.realpathSync(
    fs.mkdtempSync(join(os.tmpdir(), "situate-device-state-")),
  );
  t.after(() => fs.rmSync(home, { recursive: true, force: true }));
  const owned = join(home, "owned");
  fs.mkdirSync(owned);
  const identifier = "com.example.qualification";
  const application = join(home, "Library", "Application Support", identifier);
  const preferences = join(
    home,
    "Library",
    "Preferences",
    identifier + ".plist",
  );
  return {
    home,
    owned,
    identifier,
    application,
    preferences,
    uid: fs.lstatSync(home).uid,
  };
}

test("candidate device state archives only initially absent app namespaces without changing bytes or modes", (t) => {
  const fixture = deviceStateFixture(t);
  const { archiveCandidateDeviceState: archive } =
    captureQualificationDeviceState(fixture);
  const note = join(fixture.application, "nested", "registry.bin");
  fs.mkdirSync(join(fixture.application, "nested"), { recursive: true });
  const bytes = Buffer.from([0, 255, 1, 13, 10]);
  fs.writeFileSync(note, bytes, { mode: 0o640 });
  fs.mkdirSync(join(fixture.home, "Library", "Preferences"), {
    recursive: true,
  });
  fs.writeFileSync(fixture.preferences, "synthetic preferences");
  const sibling = join(
    fixture.home,
    "Library",
    "Application Support",
    "unrelated",
  );
  fs.mkdirSync(sibling);
  fs.writeFileSync(join(sibling, "untouched"), "retain");
  const before = fs.statSync(note);
  const destination = archive(fixture.owned);
  const moved = join(
    destination,
    "Library",
    "Application Support",
    fixture.identifier,
    "nested",
    "registry.bin",
  );
  assert.deepEqual(fs.readFileSync(moved), bytes);
  assert.equal(fs.statSync(moved).ino, before.ino);
  assert.equal(fs.statSync(moved).mode, before.mode);
  assert.equal(
    fs.readFileSync(
      join(
        destination,
        "Library",
        "Preferences",
        fixture.identifier + ".plist",
      ),
      "utf8",
    ),
    "synthetic preferences",
  );
  assert.equal(fs.existsSync(fixture.application), false);
  assert.equal(fs.existsSync(fixture.preferences), false);
  assert.equal(fs.readFileSync(join(sibling, "untouched"), "utf8"), "retain");
  assert.throws(() => archive(fixture.owned), /already archived/);
  fs.mkdirSync(fixture.application);
  fs.writeFileSync(
    join(fixture.application, "A-authored"),
    "preserve through update",
  );
  assert.equal(
    fs.readFileSync(join(fixture.application, "A-authored"), "utf8"),
    "preserve through update",
  );
});

test("qualification disables analytics independently for the candidate and predecessor", (t) => {
  const fixture = deviceStateFixture(t);
  const state = captureQualificationDeviceState(fixture);
  const analytics = join(fixture.application, "analytics-v1.json");
  assert.throws(() => state.verifyAnalyticsDisabled(), { code: "ENOENT" });
  state.disableAnalytics();
  state.verifyAnalyticsDisabled();
  assert.deepEqual(JSON.parse(fs.readFileSync(analytics, "utf8")), {
    enabled: false,
    installation_id: null,
    last_day: null,
  });
  assert.throws(() => state.disableAnalytics(), { code: "EEXIST" });
  state.archiveCandidateDeviceState(fixture.owned);
  assert.throws(() => state.verifyAnalyticsDisabled(), { code: "ENOENT" });
  state.disableAnalytics();
  state.verifyAnalyticsDisabled();
  fs.writeFileSync(
    analytics,
    JSON.stringify({ enabled: false, installation_id: null, last_day: 42 }),
  );
  assert.throws(
    () => state.verifyAnalyticsDisabled(),
    /reserved an activity event/,
  );
});

test("the first epoch 4 predecessor opens a known local workspace and must migrate it", (t) => {
  const fixture = deviceStateFixture(t);
  const state = captureQualificationDeviceState(fixture);
  state.disableAnalytics();
  const workspace = state.prepareUpgradeWorkspace(fixture.owned, "2026.12.50");
  const registry = join(fixture.application, "workspaces-v1.json");
  const handle = join(fixture.owned, "Upgrade workspace");
  assert.deepEqual(JSON.parse(fs.readFileSync(registry)), {
    version: 1,
    known: [
      {
        id: `path:${handle}`,
        name: "Upgrade workspace",
        handle,
        display: handle,
        kind: "path",
      },
    ],
    restore: [],
  });
  const note = fs.readFileSync(join(handle, "Field notes.md"), "utf8");
  assert.throws(() => workspace.verify(note, true), { expected: 4 });
  assert.throws(() => workspace.verify(note, false), { expected: 5 });
});

for (const [version, epoch] of [
  ["2026.12.72", 4],
  ["2026.12.73", 5],
]) {
  test(`qualification expects reader epoch ${epoch} for predecessor ${version}`, (t) => {
    const fixture = deviceStateFixture(t);
    const state = captureQualificationDeviceState(fixture);
    state.disableAnalytics();
    const workspace = state.prepareUpgradeWorkspace(fixture.owned, version);
    const note = fs.readFileSync(
      join(workspace.root, "Field notes.md"),
      "utf8",
    );
    assert.throws(() => workspace.verify(note, true), { expected: epoch });
  });
}

test("an older predecessor can open the original fixture but the candidate must migrate it", (t) => {
  const fixture = deviceStateFixture(t);
  const state = captureQualificationDeviceState(fixture);
  state.disableAnalytics();
  const workspace = state.prepareUpgradeWorkspace(fixture.owned, "2026.12.49");
  const note = fs.readFileSync(join(workspace.root, "Field notes.md"), "utf8");
  workspace.verify(note, true);
  assert.throws(() => workspace.verify(note, false), { expected: 5 });
});

test("pre-existing app data and dangling links cannot obtain an absent-before proof", (t) => {
  const fixture = deviceStateFixture(t);
  fs.mkdirSync(fixture.application, { recursive: true });
  assert.throws(
    () => captureQualificationDeviceState(fixture),
    /retains prior app data/,
  );
  fs.rmdirSync(fixture.application);
  fs.symlinkSync(join(fixture.home, "missing"), fixture.application);
  assert.throws(
    () => captureQualificationDeviceState(fixture),
    /retains prior app data/,
  );
});

test("archive refuses generated links and hard links before moving any app data", (t) => {
  const fixture = deviceStateFixture(t);
  const { archiveCandidateDeviceState: archive } =
    captureQualificationDeviceState(fixture);
  fs.mkdirSync(fixture.application, { recursive: true });
  fs.mkdirSync(join(fixture.home, "Library", "Preferences"), {
    recursive: true,
  });
  fs.writeFileSync(fixture.preferences, "unchanged");
  const original = join(fixture.application, "original");
  const unsafe = join(fixture.application, "unsafe");
  fs.writeFileSync(original, "synthetic");
  fs.symlinkSync(original, unsafe);
  assert.throws(() => archive(fixture.owned), /Unsafe or foreign/);
  fs.unlinkSync(unsafe);
  fs.linkSync(original, unsafe);
  assert.throws(() => archive(fixture.owned), /Unsafe or foreign/);
  assert.equal(fs.readFileSync(fixture.preferences, "utf8"), "unchanged");
  assert.equal(
    fs.existsSync(join(fixture.owned, "candidate-device-state")),
    false,
  );
});

test("archive rejects foreign ownership and swapped namespace parents before moving files", (t) => {
  const fixture = deviceStateFixture(t);
  const { archiveCandidateDeviceState: archive, disableAnalytics } =
    captureQualificationDeviceState(fixture);
  fs.mkdirSync(fixture.application, { recursive: true });
  const foreign = join(fixture.application, "foreign");
  fs.writeFileSync(foreign, "synthetic foreign owner");
  const lstat = fs.lstatSync;
  t.after(() => {
    t.mock.restoreAll();
    syncBuiltinESMExports();
  });
  const mock = t.mock.method(fs, "lstatSync", (path, ...args) => {
    const stat = lstat(path, ...args);
    return path === foreign
      ? Object.assign(stat, { uid: fixture.uid + 1 })
      : stat;
  });
  syncBuiltinESMExports();
  assert.throws(() => archive(fixture.owned), /Unsafe or foreign/);
  mock.mock.restore();
  syncBuiltinESMExports();
  fs.renameSync(
    join(fixture.home, "Library"),
    join(fixture.home, "moved-library"),
  );
  fs.symlinkSync(
    join(fixture.home, "moved-library"),
    join(fixture.home, "Library"),
  );
  assert.throws(() => disableAnalytics(), /Unsafe application data parent/);
  assert.throws(() => archive(fixture.owned), /Unsafe application data parent/);
  assert.equal(
    fs.existsSync(join(fixture.owned, "candidate-device-state")),
    false,
  );
});
