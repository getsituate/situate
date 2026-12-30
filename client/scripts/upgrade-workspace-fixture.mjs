import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import {
  constants,
  closeSync,
  fstatSync,
  lstatSync,
  mkdirSync,
  openSync,
  readFileSync,
  readdirSync,
  realpathSync,
  writeFileSync,
} from "node:fs";
import { dirname, join } from "node:path";
import { inflateSync } from "node:zlib";
import fixture from "./fixtures/upgrade-016/workspace.mjs";

const { directories, files: workspace } = fixture;

export const upgradeWorkspaceName = "Upgrade workspace";
export const upgradeNote = "Field notes.md";
export const upgradeNoteBefore = "# Field notes\n\nStation A: light rain.\n";
export const upgradeNoteAfter =
  "# Field notes\n\nStation A: light rain.\n\nStation B: clear.\n";
const histories = [
  ".situate/conversations/21111111-1111-4111-8111-111111111111/history.jsonl",
  ".situate/conversations/22222222-2222-4222-8222-222222222222/history.jsonl",
];
const pluginPackage = ".situate/plugins/upgrade-fixture";
const pluginState = `${pluginPackage}/.runtime/runtime-state.json`;
const pluginManifest = `${pluginPackage}/code/plugin.json`;
const retained = [
  "Checklist.md",
  ".situate/working-method.md",
  ...histories,
  ".situate/plugins/upgrade-fixture/code/service.js",
  ...Object.keys(workspace).filter((relative) =>
    relative.includes("/history.git/objects/"),
  ),
];

function bytes(relative) {
  const value = Buffer.from(workspace[relative], "base64");
  assert(
    value.length <= 128 * 1024 &&
      value.toString("base64") === workspace[relative],
    "Invalid upgrade fixture bytes",
  );
  return value;
}

export function materializeUpgradeWorkspace(parent) {
  const root = join(parent, upgradeWorkspaceName);
  assert(
    lstatSync(parent).isDirectory() && realpathSync(parent) === parent,
    "Upgrade fixture parent is not owned storage",
  );
  const paths = Object.keys(workspace);
  assert(
    paths.length + directories.length <= 256 &&
      [...directories, ...paths].every((path) =>
        path
          .split("/")
          .every(
            (part) =>
              /^[a-zA-Z0-9._ -]+$/.test(part) && part !== "." && part !== "..",
          ),
      ),
    "Invalid upgrade fixture paths",
  );
  const directoriesByPath = new Set(directories);
  assert(
    paths.every(
      (path) => dirname(path) === "." || directoriesByPath.has(dirname(path)),
    ),
    "Missing fixture directory",
  );
  mkdirSync(root, { mode: 0o700 });
  for (const relative of directories)
    mkdirSync(join(root, relative), { mode: 0o700 });
  for (const relative of paths) {
    const path = join(root, relative);
    writeFileSync(path, bytes(relative), { flag: "wx", mode: 0o600 });
  }
  return root;
}

export function writeUpgradeRegistry(registry, workspace) {
  // A folder without the predecessor's local registration is a copy, not
  // evidence that the user enabled its plugin on this installation.
  const handle = realpathSync(workspace);
  writeFileSync(
    registry,
    JSON.stringify({
      version: 1,
      known: [
        {
          id: `path:${handle}`,
          name: upgradeWorkspaceName,
          handle,
          display: handle,
          kind: "path",
        },
      ],
      restore: [],
    }),
    { flag: "wx", mode: 0o600 },
  );
}

function retainedBytes(root, relative) {
  const path = join(root, relative);
  assert.equal(
    realpathSync(path),
    path,
    "Retained upgrade fixture path is linked",
  );
  const fd = openSync(
    path,
    constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK,
  );
  try {
    const stat = fstatSync(fd);
    assert(
      stat.isFile() && stat.nlink === 1 && stat.size <= 128 * 1024,
      "Invalid retained upgrade fixture file",
    );
    return readFileSync(fd);
  } finally {
    closeSync(fd);
  }
}

export function verifyUpgradeDraft(root, expectedDraft) {
  const name = createHash("sha1")
    .update(`blob ${Buffer.byteLength(upgradeNote)}\0${upgradeNote}`)
    .digest("hex");
  const { version, draft } = JSON.parse(
    retainedBytes(root, `.situate/drafts/${name}.json`),
  );
  assert(
    version === 1 &&
      draft?.path === upgradeNote &&
      draft.base?.text === upgradeNoteAfter &&
      draft.text === expectedDraft,
    "Cancelled upgrade did not retain the exact draft",
  );
}

// Match DeviceActivation::prepare. Another installation of the same workspace
// or a reinstalled package must not satisfy the upgrade check.
export function upgradeActivationPath(root, profile) {
  const identity = `${pluginPackage}/.runtime/identity`;
  const incarnation = retainedBytes(root, identity);
  assert(
    incarnation.equals(bytes(identity)),
    "Upgrade plugin identity changed",
  );
  const marker = lstatSync(join(root, ".situate"), { bigint: true });
  assert(marker.isDirectory(), "Invalid workspace marker");
  const binding = Buffer.alloc(20);
  binding.writeBigUInt64BE(marker.ino);
  binding.writeBigUInt64BE(marker.birthtimeNs / 1_000_000_000n, 8);
  binding.writeUInt32BE(Number(marker.birthtimeNs % 1_000_000_000n), 16);
  const location = createHash("sha256")
    .update("situate-plugin-device-location-v1")
    .update(binding)
    .update(realpathSync(root))
    .digest("hex");
  return join(
    realpathSync(profile),
    "plugin-activation-v1",
    location,
    `upgrade-fixture-${incarnation}`,
    "runtime-state.json",
  );
}

function runtimeKey(...parts) {
  const hash = createHash("sha256");
  for (const part of parts) {
    const length = Buffer.alloc(8);
    length.writeBigUInt64BE(BigInt(Buffer.byteLength(part)));
    hash.update(length).update(part);
  }
  return hash.digest("hex");
}

export function upgradeTranscripts(root, profile) {
  const marker = lstatSync(join(root, ".situate"), { bigint: true });
  const inode = Buffer.alloc(8);
  inode.writeBigUInt64BE(marker.ino);
  const created = Buffer.alloc(16);
  created.writeBigUInt64BE(marker.birthtimeNs, 8);
  const directory = join(
    realpathSync(profile),
    "conversation-runtime-v1",
    runtimeKey(realpathSync(root), inode, created),
  );
  return histories.map((relative) => {
    const chat = relative.split("/")[2];
    const records = [];
    const expected =
      bytes(relative)
        .toString()
        .trimEnd()
        .split("\n")
        .map((line) => {
          const entry = JSON.parse(line);
          const message = entry.data.message;
          delete message.structuredContent;
          if (message.role === "assistant") {
            for (const block of message.content) {
              if (block.type === "toolCall") block.arguments = {};
            }
          }
          if (JSON.stringify(entry) === line) return line;
          // The migration serializes modified JSON objects in key order.
          const portable = JSON.stringify(entry, (_, value) =>
            value && typeof value === "object" && !Array.isArray(value)
              ? Object.fromEntries(
                  Object.entries(value).sort(([a], [b]) =>
                    a < b ? -1 : a > b ? 1 : 0,
                  ),
                )
              : value,
          );
          const name = runtimeKey(chat, portable + "\n");
          const original = line + "\n";
          records.push({
            name,
            bytes: Buffer.from(runtimeKey(name, original) + original),
          });
          return portable;
        })
        .join("\n") + "\n";
    return { relative, expected: Buffer.from(expected), directory, records };
  });
}

export function verifyUpgradeWorkspace(
  root,
  expectedNote,
  { profile, legacyWorkspace = false, epochFour = false } = {},
) {
  assert(
    retainedBytes(root, upgradeNote).equals(Buffer.from(expectedNote)),
    "Upgrade note differs from the expected saved content",
  );
  const upgraded = profile && !legacyWorkspace;
  if (upgraded) {
    const metadata = JSON.parse(
      retainedBytes(root, ".situate/migrations.json"),
    );
    assert.equal(metadata.minimumReaderEpoch, epochFour ? 4 : 5);
    assert.equal(
      metadata.minimumAppVersion,
      epochFour ? "2026.12.42" : "2026.12.73",
    );
    if (!epochFour) {
      assert(
        !lstatSync(join(root, pluginPackage, ".situate/history.git"), {
          throwIfNoEntry: false,
        }),
        "Plugin still has a separate repository",
      );
    }
    const cursor = retainedBytes(
      root,
      ".situate/history.git/refs/situate/files",
    ).toString();
    const main = retainedBytes(
      root,
      ".situate/history.git/refs/heads/main",
    ).toString();
    assert.match(cursor, /^[a-f0-9]{40}\n$/);
    assert.match(main, /^[a-f0-9]{40}\n$/);
    assert.notEqual(cursor, main, "Missing workspace checkpoint");
  }
  if (upgraded) {
    for (const transcript of upgradeTranscripts(root, profile)) {
      assert(
        retainedBytes(root, transcript.relative).equals(transcript.expected),
        "Portable transcript differs from the original conversation",
      );
      for (const record of transcript.records) {
        assert(
          retainedBytes(transcript.directory, record.name).equals(record.bytes),
          "Local conversation details were not preserved",
        );
      }
    }
  }
  for (const relative of retained) {
    if (upgraded && histories.includes(relative)) continue;
    if (
      upgraded &&
      relative.startsWith(`${pluginPackage}/.situate/history.git/objects/`)
    ) {
      const shared = relative.slice(pluginPackage.length + 1);
      const inflate = (input) =>
        inflateSync(input, { maxOutputLength: 2 * 1024 * 1024 });
      assert(
        inflate(retainedBytes(root, shared)).equals(inflate(bytes(relative))),
        "Plugin revision missing from workspace history",
      );
      assert(
        !lstatSync(join(root, relative), { throwIfNoEntry: false }),
        "Plugin object still stored twice",
      );
      continue;
    }
    assert(
      retainedBytes(root, relative).equals(bytes(relative)),
      `Upgrade fixture lost retained state: ${relative}`,
    );
  }
  const legacy = lstatSync(join(root, pluginState), { throwIfNoEntry: false });
  if (upgraded)
    assert(!legacy, "Activation remained in the portable workspace");
  const state = JSON.parse(
    legacy || !profile
      ? retainedBytes(root, pluginState)
      : retainedBytes(
          dirname(upgradeActivationPath(root, profile)),
          "runtime-state.json",
        ),
  );
  const baseline = JSON.parse(bytes(pluginState));
  const [plugin] = state.plugins;
  const [original] = baseline.plugins;
  const manifest = retainedBytes(root, pluginManifest);
  if (!manifest.equals(bytes(pluginManifest))) {
    assert.deepEqual(
      JSON.parse(manifest),
      {
        ...JSON.parse(bytes(pluginManifest)),
        schemaVersion: 3,
        kind: "tool",
      },
      "Unexpected plugin manifest migration",
    );
    let migratedRef = `${pluginPackage}/.situate/history.git/refs/situate/migrations/plugin-manifests/${original.revision}`;
    if (upgraded && !epochFour) {
      const directory = ".situate/history.git/refs/situate/plugins";
      const names = readdirSync(join(root, directory)).filter((name) =>
        name.endsWith(`-${original.revision}`),
      );
      assert.equal(
        names.length,
        1,
        "Missing or ambiguous plugin migration ref",
      );
      migratedRef = `${directory}/${names[0]}`;
    }
    assert(
      /^[a-f0-9]{40}$/.test(plugin?.revision) &&
        plugin.revision !== original.revision &&
        retainedBytes(root, migratedRef).toString().trim() === plugin.revision,
      "Enabled plugin revision does not match the retained migration revision",
    );
    original.revision = plugin.revision;
  }
  assert.deepEqual(
    state,
    baseline,
    "Upgrade fixture lost the enabled source revision",
  );
}
