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

export function verifyUpgradeWorkspace(
  root,
  expectedNote,
  { profile, predecessor } = {},
) {
  assert(
    retainedBytes(root, upgradeNote).equals(Buffer.from(expectedNote)),
    "Upgrade note differs from the expected saved content",
  );
  const upgraded = profile && !predecessor;
  if (upgraded) {
    const metadata = JSON.parse(
      retainedBytes(root, ".situate/migrations.json"),
    );
    assert.equal(metadata.minimumReaderEpoch, 4);
    assert.equal(metadata.minimumAppVersion, "2026.12.39");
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
  for (const relative of retained) {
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
  if (profile && !predecessor)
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
    const migratedRef = `${pluginPackage}/.situate/history.git/refs/situate/migrations/plugin-manifests/${original.revision}`;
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
