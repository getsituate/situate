import assert from "node:assert/strict";
import {
  access,
  lstat,
  mkdir,
  mkdtemp,
  readFile,
  realpath,
  rename,
  rm,
  symlink,
  writeFile,
} from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { captureGuestProfile } from "./guide-capture-profile.mjs";

const support = "Library/Application Support/com.getsituate.app";
const prefs = "Library/Preferences/com.getsituate.app.plist";
const keychain = "Library/Keychains/login.keychain-db";
const missing = (path) => assert.rejects(access(path), { code: "ENOENT" });
async function put(path, text) {
  await mkdir(dirname(path), { recursive: true });
  await writeFile(path, text);
}
async function fixture(t, move) {
  const base = await realpath(await mkdtemp(join(tmpdir(), "guide-profile-")));
  t.after(() => rm(base, { recursive: true, force: true }));
  const home = join(base, "home");
  const root = join(base, "run");
  const owner = join(base, "owner");
  for (const dir of [home, root, owner]) await mkdir(dir);
  return {
    home,
    root,
    retention: join(root, ".native-vm-retain"),
    lease: join(owner, ".native-vm-profile-active"),
    profile: captureGuestProfile({
      home,
      root,
      owner,
      uid: (await lstat(home)).uid,
      move: move ?? (process.platform === "darwin" ? undefined : rename),
    }),
  };
}

test("the capture uses the normal account with only Situate state swapped and restores the original", async (t) => {
  const { home, root, profile, retention, lease } = await fixture(t);
  await put(join(home, support, "settings.json"), "original data");
  await put(join(home, keychain), "untouched keychain");
  await profile.stage();
  await missing(join(home, support));
  await access(retention);
  await access(lease);
  assert.equal(profile.data, join(home, support));
  await put(join(profile.data, "settings.json"), "capture data");
  await put(join(home, prefs), "capture preferences");
  await profile.restore();
  assert.equal(
    await readFile(join(home, support, "settings.json"), "utf8"),
    "original data",
  );
  assert.equal(
    await readFile(join(home, keychain), "utf8"),
    "untouched keychain",
  );
  assert.equal(
    await readFile(join(root, "capture-profile", prefs), "utf8"),
    "capture preferences",
  );
  await missing(join(home, prefs));
  await missing(retention);
  await missing(lease);
});

test("a partial stage restores only the already backed-up originals", async (t) => {
  let moves = 0;
  const { home, profile, retention, lease } = await fixture(
    t,
    async (from, to) => {
      if (++moves === 2) throw new Error("Synthetic backup failure");
      await rename(from, to);
    },
  );
  await put(join(home, support, "settings.json"), "original data");
  await put(join(home, prefs), "original preferences");
  await assert.rejects(profile.stage(), /Synthetic backup failure/);
  await access(lease);
  await profile.restore();
  assert.equal(
    await readFile(join(home, support, "settings.json"), "utf8"),
    "original data",
  );
  assert.equal(
    await readFile(join(home, prefs), "utf8"),
    "original preferences",
  );
  await missing(retention);
  await missing(lease);
});

test("an unsafe app profile path leaves the original and recovery markers intact", async (t) => {
  const { home, root, profile, retention, lease } = await fixture(t);
  await put(join(home, support, "settings.json"), "original data");
  await profile.stage();
  await symlink(root, join(home, support));
  await assert.rejects(profile.restore(), /Unsafe Situate app profile path/);
  assert.equal(
    await readFile(
      join(root, "original-profile", support, "settings.json"),
      "utf8",
    ),
    "original data",
  );
  await access(retention);
  await access(lease);
});
