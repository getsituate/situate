import assert from "node:assert/strict";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  realpathSync,
  renameSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import {
  materializeUpgradeWorkspace,
  upgradeActivationPath,
  upgradeTranscripts,
  upgradeNote,
  upgradeNoteBefore,
  upgradeNoteAfter,
  upgradeWorkspaceName,
  verifyUpgradeDraft,
  verifyUpgradeWorkspace,
} from "./upgrade-workspace-fixture.mjs";
import { upgradeWorkspaceJourney } from "./upgrade-workspace-journey.mjs";

function materialized(t) {
  const parent = mkdtempSync(
    join(realpathSync(tmpdir()), "situate-upgrade-test-"),
  );
  t.after(() => rmSync(parent, { recursive: true, force: true }));
  return { parent, root: materializeUpgradeWorkspace(parent) };
}

test("historical fixture retains file revisions, both transcripts and plugin code", (t) => {
  const { parent, root } = materialized(t);
  verifyUpgradeWorkspace(root, upgradeNoteBefore);
  assert.throws(() => materializeUpgradeWorkspace(parent), { code: "EEXIST" });
  const history = (id) =>
    readFileSync(
      join(root, ".situate/conversations", id, "history.jsonl"),
      "utf8",
    )
      .trimEnd()
      .split("\n")
      .map(JSON.parse);
  const messages = [
    "21111111-1111-4111-8111-111111111111",
    "22222222-2222-4222-8222-222222222222",
  ]
    .flatMap(history)
    .map((entry) => entry.data.message);
  const calls = messages
    .filter((message) => message.role === "assistant")
    .flatMap((message) =>
      message.content
        .filter((block) => block.type === "toolCall")
        .map((block) => block.name),
    );
  assert.deepEqual(calls, [
    "ls",
    "read",
    "find",
    "grep",
    "history",
    "read_revision",
    "write",
    "edit",
    "create_batch",
    "list_conversations",
    "read_conversation",
    "web_search",
    "web_fetch",
    "open_view",
    "reveal_content",
    "open_conversation",
    "shell",
    "ask_question",
  ]);
  assert.equal(
    messages.filter(
      (message) => message.role === "toolResult" && message.isError,
    ).length,
    3,
  );
  assert.throws(
    () => verifyUpgradeWorkspace(root, upgradeNoteAfter),
    /expected saved content/,
  );
  writeFileSync(join(root, upgradeNote), upgradeNoteAfter);
  verifyUpgradeWorkspace(root, upgradeNoteAfter);
  writeFileSync(join(root, "Checklist.md"), "overwritten");
  assert.throws(
    () => verifyUpgradeWorkspace(root, upgradeNoteAfter),
    /lost retained state/,
  );
});

test("cancellation requires the predecessor's exact persisted draft", (t) => {
  const { root } = materialized(t);
  const draft = `${upgradeNoteAfter}\nUnsaved cancellation marker\n`;
  const file = join(
    root,
    ".situate/drafts/8219f709db5ea809757bda962d9c1bf13ace0317.json",
  );
  assert.throws(() => verifyUpgradeDraft(root, draft), { code: "ENOENT" });
  writeFileSync(
    file,
    JSON.stringify({
      version: 1,
      draft: {
        path: upgradeNote,
        base: { text: upgradeNoteAfter },
        text: draft,
      },
    }),
  );
  verifyUpgradeDraft(root, draft);
  assert.throws(
    () => verifyUpgradeDraft(root, upgradeNoteAfter),
    /exact draft/,
  );
});

test("fixture verification rejects linked retained files", (t) => {
  const { parent, root } = materialized(t);
  const outside = join(parent, "outside.md");
  writeFileSync(outside, upgradeNoteBefore);
  rmSync(join(root, upgradeNote));
  symlinkSync(outside, join(root, upgradeNote));
  assert.throws(
    () => verifyUpgradeWorkspace(root, upgradeNoteBefore),
    /is linked/,
  );
});

test("the retained document source returns bounded synthetic data for its own references", async (t) => {
  const { root } = materialized(t);
  const code = readFileSync(
    join(root, ".situate/plugins/upgrade-fixture/code/service.js"),
  );
  const { default: source } = await import(
    `data:text/javascript;base64,${code.toString("base64")}`
  );
  const service = source().exports;
  const descriptor = await service.documentSourceDescribe();
  assert.equal(descriptor.label, "Sample field archive");
  const list = await service.documentSourceList();
  const [item] = list.items;
  assert.deepEqual(item.ref.source, descriptor.source);
  const result = await service.documentSourceContent({
    ref: item.ref,
    maxChars: 128,
  });
  assert.equal(result.text, "Station A: light rain.");
  assert.deepEqual(result.provenance.ref, item.ref);
  assert.equal(
    (await service.documentSourceContent({ ref: item.ref, maxChars: 9 }))
      .truncated,
    true,
  );
  assert.equal(
    (
      await service.documentSourceContent({
        ref: { ...item.ref, id: "elsewhere" },
        maxChars: 128,
      })
    ).status,
    "error",
  );
});

test("device activation must match this installation, package and enabled revision", (t) => {
  const { parent, root } = materialized(t);
  const verify = (profile = parent) =>
    verifyUpgradeWorkspace(root, upgradeNoteBefore, { profile });
  verifyUpgradeWorkspace(root, upgradeNoteBefore, {
    profile: parent,
    legacyWorkspace: true,
  });
  assert.throws(() => verify(), /Expected values|ENOENT/);
  const marker = join(root, ".situate");
  const history = join(marker, "history.git");
  const packages = join(
    marker,
    "plugins/upgrade-fixture/.situate/history.git/objects",
  );
  writeFileSync(
    join(marker, "migrations.json"),
    JSON.stringify({
      minimumReaderEpoch: 5,
      minimumAppVersion: "2026.12.73",
      lastAppliedMigration: 5,
    }),
  );
  mkdirSync(join(history, "refs/situate"), { recursive: true });
  writeFileSync(join(history, "refs/situate/files"), "f".repeat(40) + "\n");
  for (const path of readdirSync(packages, { recursive: true }).filter((name) =>
    /^[a-f0-9]{2}\/[a-f0-9]{38}$/.test(name.replaceAll("\\", "/")),
  )) {
    const target = join(history, "objects", path);
    mkdirSync(dirname(target), { recursive: true });
    renameSync(join(packages, path), target);
  }
  assert.throws(() => verify(), /separate repository/);
  rmSync(dirname(packages), { recursive: true });
  assert.throws(() => verify(), /Portable transcript/);
  const transcripts = upgradeTranscripts(root, parent);
  for (const { relative, expected, directory, records } of transcripts) {
    writeFileSync(join(root, relative), expected);
    mkdirSync(directory, { recursive: true });
    for (const record of records)
      writeFileSync(join(directory, record.name), record.bytes);
  }
  const {
    directory,
    records: [first],
  } = transcripts[0];
  const privateFile = join(directory, first.name);
  writeFileSync(privateFile, "wrong record");
  assert.throws(() => verify(), /Local conversation details/);
  writeFileSync(privateFile, first.bytes);
  assert.throws(() => verify(), /remained in the portable workspace/);
  const runtime = join(root, ".situate/plugins/upgrade-fixture/.runtime");
  const file = upgradeActivationPath(root, parent);
  mkdirSync(dirname(file), { recursive: true });
  renameSync(join(runtime, "runtime-state.json"), file);
  verify();
  const other = join(parent, "other");
  mkdirSync(other);
  assert.throws(() => verify(other), { code: "ENOENT" });
  const state = JSON.parse(readFileSync(file));
  state.plugins[0].enabled = false;
  writeFileSync(file, JSON.stringify(state));
  assert.throws(() => verify(), /lost the enabled source revision/);
  writeFileSync(
    join(runtime, "identity"),
    "11111111-1111-4111-8111-111111111111",
  );
  assert.throws(() => verify(), /plugin identity changed/);
});

test("opening an upgrade fixture accepts only the expected manifest migration and matching revision", async (t) => {
  const { root } = materialized(t);
  const plugin = join(root, ".situate/plugins/upgrade-fixture");
  const manifest = join(plugin, "code/plugin.json");
  const stateFile = join(plugin, ".runtime/runtime-state.json");
  const state = JSON.parse(readFileSync(stateFile));
  const [row] = state.plugins;
  const refDir = join(
    plugin,
    ".situate/history.git/refs/situate/migrations/plugin-manifests",
  );
  mkdirSync(refDir, { recursive: true });
  const ref = join(refDir, row.revision);
  row.revision = "a".repeat(40);
  const migrated = {
    ...JSON.parse(readFileSync(manifest)),
    schemaVersion: 3,
    kind: "tool",
  };
  writeFileSync(manifest, JSON.stringify(migrated));
  writeFileSync(stateFile, JSON.stringify(state));
  writeFileSync(ref, `${row.revision}\n`);
  const journey = upgradeWorkspaceJourney({
    actions: async () => {},
    verify: (note) => verifyUpgradeWorkspace(root, note),
  });
  await journey.open();
  const verify = () => verifyUpgradeWorkspace(root, upgradeNoteBefore);
  row.enabled = false;
  writeFileSync(stateFile, JSON.stringify(state));
  assert.throws(verify, /lost the enabled source revision/);
  row.enabled = true;
  writeFileSync(stateFile, JSON.stringify(state));
  writeFileSync(ref, "bad revision\n");
  assert.throws(verify, /does not match the retained migration revision/);
  writeFileSync(ref, `${row.revision}\n`);
  writeFileSync(manifest, JSON.stringify({ ...migrated, exports: [] }));
  assert.throws(verify, /Unexpected plugin manifest migration/);
});

test("the native reopen checks a saved note without exercising the updater", async () => {
  const actions = [];
  const notes = [];
  const journey = upgradeWorkspaceJourney({
    actions: async (items) => actions.push(...items),
    appName: "Situate Smoke",
    verify: async (note) => notes.push(note),
  });
  await journey.reopen(upgradeNoteAfter);
  assert.deepEqual(notes, [upgradeNoteAfter]);
  const scopedTargets = actions.flatMap((action) =>
    Object.values(action).filter((target) => target.window),
  );
  assert.ok(scopedTargets.length > 0);
  assert.deepEqual(
    [...new Set(scopedTargets.map((target) => target.window))],
    [`${upgradeWorkspaceName} — Situate Smoke`],
  );
  assert.deepEqual(
    actions.flatMap(({ navigation }) => (navigation ? [navigation.name] : [])),
    ["Archive follow-up", "Plugins", "Files"],
  );
  assert.ok(
    actions.some(
      ({ assert: target }) =>
        target?.name === "Markdown source" && target.value === upgradeNoteAfter,
    ),
  );
});

test("the legacy restart flow verifies cancellation before replacing the app", async () => {
  const steps = [];
  const journey = upgradeWorkspaceJourney({
    legacyRestartFlow: true,
    actions: async (items) => steps.push(...items),
    verify: async (note) => steps.push({ saved: note }),
    verifyCancellation: async (draft) => steps.push({ cancelledDraft: draft }),
    writable: async (value) => steps.push({ writable: value }),
  });
  await journey.open();
  await journey.author();
  await journey.update();
  await journey.reopen();
  const indices = steps.flatMap((step, index) =>
    step.click?.name === "Install and restart" ? [index] : [],
  );
  const cancellation = steps.findIndex((step) => step.click?.name === "Cancel");
  const notices = steps.flatMap((step, index) =>
    step.click?.name === "Update available" ? [index] : [],
  );
  const retry = steps.findIndex(
    (step) => step.click?.name === "Try installation again",
  );
  const unsaved = `${upgradeNoteAfter}\nUnsaved cancellation marker\n`;
  const draft = steps.findIndex(
    (step) =>
      step.assert?.name === "Retained unsaved source" &&
      step.assert.value === unsaved,
  );
  const unchanged = steps.findIndex((step) => step.cancelledDraft === unsaved);
  const writable = steps.findIndex((step) => step.writable === true);
  assert.equal(indices.length, 3);
  assert.equal(notices.length, 1);
  assert.ok(
    notices[0] < indices[0] && indices[1] < draft && draft < cancellation,
  );
  assert.ok(cancellation < unchanged && unchanged < writable);
  assert.ok(writable < retry && retry < indices[2]);
  assert.deepEqual(
    steps.filter((step) => "writable" in step),
    [{ writable: false }, { writable: true }],
  );
  assert.deepEqual(
    steps.filter((step) => "saved" in step).map((step) => step.saved),
    [upgradeNoteBefore, upgradeNoteAfter, upgradeNoteAfter, unsaved],
  );
});

for (const running of [false, true]) {
  test(`the update keeps draft protection when actions are ${running ? "running" : "idle"}`, async () => {
    const steps = [];
    const journey = upgradeWorkspaceJourney({
      actions: async (items, onPending) => {
        if (items[0].assert?.name === "Keep your unsaved changes") {
          await onPending?.();
          await onPending?.();
          if (running)
            assert.equal(steps.at(-1)?.click?.name, "Stop actions and restart");
        }
        steps.push(...items);
      },
      observe: async (target) => {
        assert.deepEqual(target, {
          role: "AXStaticText",
          name: "Restart to update Situate?",
          window: "Upgrade workspace — Situate",
        });
        return running;
      },
      verify: async () => {},
      verifyCancellation: async () => steps.push({ cancelled: true }),
      writable: async (value) => steps.push({ writable: value }),
    });
    const confirmRetry = await journey.update();
    await confirmRetry?.();
    await confirmRetry?.();
    assert.deepEqual(
      steps.flatMap((step) => {
        if (step.click) return [step.click.name];
        if (step.assert?.role === "AXStaticText") return [step.assert.name];
        if (step.cancelled) return ["Cancelled update verified"];
        if (step.writable === true) return ["Workspace writable again"];
        return [];
      }),
      [
        "Action could not be completed",
        "Dismiss",
        "Not saved",
        "Update available",
        "The update is verified and ready to install.",
        "Install and restart",
        ...(running ? ["Stop actions and restart"] : []),
        "Keep your unsaved changes",
        "Cancel",
        "Force update and restart?",
        "Not now",
        "Cancelled update verified",
        "Workspace writable again",
        "Try installation again",
        ...(running ? ["Stop actions and restart"] : []),
      ],
    );
  });
}
