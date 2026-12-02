import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { lstat, mkdir, rm, writeFile } from "node:fs/promises";
import { dirname, join } from "node:path";
import { promisify } from "node:util";

const identifier = "com.getsituate.app";
const paths = [
  `Application Support/${identifier}`,
  `Caches/${identifier}`,
  `Containers/${identifier}`,
  `Cookies/${identifier}.binarycookies`,
  `HTTPStorages/${identifier}`,
  `Preferences/${identifier}.plist`,
  `Saved Application State/${identifier}.savedState`,
  `WebKit/${identifier}`,
].map((path) => `Library/${path}`);

const execute = promisify(execFile);
async function renameExclusive(source, destination) {
  // renamex_np with RENAME_EXCL keeps restoration from replacing a path recreated by macOS.
  await execute("/usr/bin/python3", [
    "-c",
    `
import ctypes, os, sys
rename = ctypes.CDLL(None, use_errno=True).renamex_np
rename.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_uint]
if rename(os.fsencode(sys.argv[1]), os.fsencode(sys.argv[2]), 4) != 0:
    raise SystemExit(os.strerror(ctypes.get_errno()))
`,
    source,
    destination,
  ]);
}

async function existing(path) {
  try {
    return await lstat(path);
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
  }
}

export function captureGuestProfile({
  home,
  root,
  owner,
  uid,
  move = renameExclusive,
}) {
  const backup = join(root, "original-profile");
  const retention = join(root, ".native-vm-retain");
  const lease = join(owner, ".native-vm-profile-active");
  let marked = false;
  let leased = false;
  let staged = false;

  async function check(path) {
    let candidate = home;
    const parts = ["", ...path.split("/")];
    for (const [index, part] of parts.entries()) {
      candidate = join(candidate, part);
      const entry = await existing(candidate);
      if (!entry) return false;
      assert(
        entry.uid === uid &&
          (entry.isDirectory() ||
            (index === parts.length - 1 &&
              entry.isFile() &&
              entry.nlink === 1)),
        "Unsafe Situate app profile path in guest account",
      );
    }
    return true;
  }

  async function transfer(from, to) {
    await mkdir(dirname(to), { recursive: true, mode: 0o700 });
    assert(
      !(await existing(to)),
      "Refusing to overwrite Situate app profile data",
    );
    await move(from, to);
  }

  return {
    data: join(home, paths[0]),
    async stage() {
      const present = [];
      for (const path of paths) if (await check(path)) present.push(path);
      await mkdir(backup, { mode: 0o700 });
      await writeFile(
        retention,
        "Restore the guest app profile before removing this run.\n",
        { mode: 0o600, flag: "wx" },
      );
      marked = true;
      await writeFile(lease, "Guest app profile restoration pending.\n", {
        mode: 0o600,
        flag: "wx",
      });
      leased = true;
      for (const path of present)
        await transfer(join(home, path), join(backup, path));
      await writeFile(
        join(root, "profile-staged"),
        "The original profile was moved before the capture app could launch.\n",
        { mode: 0o600, flag: "wx" },
      );
      staged = true;
    },
    async restore() {
      if (!marked) return false;
      if (staged) {
        for (const path of paths) {
          if (await check(path))
            await transfer(
              join(home, path),
              join(root, "capture-profile", path),
            );
        }
      }
      for (const path of paths) {
        const original = join(backup, path);
        if (!(await existing(original))) continue;
        await check(path);
        await transfer(original, join(home, path));
      }
      if (leased) await rm(lease);
      await rm(retention);
      return true;
    },
  };
}
