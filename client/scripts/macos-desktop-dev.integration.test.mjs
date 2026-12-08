import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { access, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

import { macosDesktopDevRunner } from "./macos-desktop-dev.mjs";

for (const fixture of [
  { name: "Situate - test-branch" },
  {
    name: "Situate - test-branch (primary)",
    profile: "primary",
    version: "2026.12.4",
    identifier: "dev.situate.client.sync.primary",
  },
  {
    name: "Situate - test-branch (2)",
    profile: "secondary",
    version: "2026.12.4",
    identifier: "dev.situate.client.sync.secondary",
  },
  {
    name: "Situate - test-branch (3)",
    profile: "client-3",
    version: "2026.12.4",
    identifier: "dev.situate.client.sync.client-3",
  },
])
  test(
    `the macOS runner starts the ${fixture.profile ?? "worktree"} bundle in the same process`,
    { skip: process.platform !== "darwin", timeout: 30000 },
    async (t) => {
      const target = fileURLToPath(new URL("../target/", import.meta.url));
      await mkdir(target, { recursive: true });
      const directory = await mkdtemp(join(target, "desktop dev test-"));
      t.after(() => rm(directory, { recursive: true, force: true }));
      const root = join(directory, "app");
      const tauri = join(root, "src-tauri");
      await mkdir(join(tauri, "src"), { recursive: true });
      await writeFile(
        join(tauri, "Cargo.toml"),
        '[package]\nname = "situate-client"\nversion = "0.1.0"\nedition = "2024"\n[workspace]\n',
      );
      await writeFile(
        join(tauri, "src/main.rs"),
        `fn main() {
          println!("pid={} arg={} path={}", std::process::id(), std::env::args().nth(1).unwrap(), std::env::current_exe().unwrap().display());
      }\n`,
      );
      await writeFile(
        join(tauri, "tauri.conf.json"),
        JSON.stringify({
          productName: "Situate",
          version: "0.1.0",
          identifier: "com.getsituate.app",
        }),
      );
      const runner = macosDesktopDevRunner(root, fixture.name, {
        profile: fixture.profile,
        version: fixture.version,
      });
      const child = spawn(
        runner.cmd,
        [
          "run",
          "--quiet",
          ...runner.args,
          "--target-dir",
          join(directory, "build"),
          "--",
          "an argument",
        ],
        { cwd: tauri, stdio: ["ignore", "pipe", "pipe"] },
      );
      const done = once(child, "close");
      let output = "";
      child.stdout.on("data", (data) => {
        output += data;
      });
      child.stderr.on("data", (data) => {
        output += data;
      });
      const [code] = await done;
      assert.equal(code, 0, output);
      assert.ok(output.includes(`pid=${child.pid} arg=an argument`), output);
      assert.ok(
        output.includes(`${fixture.name}.app/Contents/MacOS/situate-client`),
        output,
      );

      const profile = join(
        directory,
        "target/desktop-dev",
        fixture.profile ?? "",
        "debug",
      );
      await assert.rejects(access(join(profile, "situate-client")), {
        code: "ENOENT",
      });
      const plist = join(
        profile,
        `bundle/macos/${fixture.name}.app/Contents/Info.plist`,
      );
      const info = JSON.parse(
        execFileSync(
          "/usr/bin/plutil",
          ["-convert", "json", "-o", "-", plist],
          {
            encoding: "utf8",
          },
        ),
      );
      assert.equal(info.CFBundleName, fixture.name);
      assert.equal(info.CFBundleDisplayName, fixture.name);
      assert.equal(info.CFBundleShortVersionString, fixture.version ?? "0.1.0");
      if (fixture.identifier) {
        assert.equal(info.CFBundleIdentifier, fixture.identifier);
      } else {
        assert.match(
          info.CFBundleIdentifier,
          /^com\.getsituate\.dev\.worktree-[a-f0-9]{24}$/,
        );
      }
    },
  );
