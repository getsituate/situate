import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import { access, mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

import { macosDesktopDevRunner } from "./macos-desktop-dev.mjs";

const identityVariable = "SITUATE_MACOS_DEV_SIGNING_IDENTITY";
const macos = process.platform === "darwin";

async function project(t) {
  const target = fileURLToPath(new URL("../target/", import.meta.url));
  await mkdir(target, { recursive: true });
  const directory = await mkdtemp(join(target, "desktop dev test-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const root = join(directory, "client/app");
  const tauri = join(root, "src-tauri");
  await mkdir(join(tauri, "src"), { recursive: true });
  await writeFile(
    join(tauri, "Cargo.toml"),
    '[package]\nname = "situate-client"\nversion = "0.1.0"\nedition = "2024"\n[workspace]\n',
  );
  await writeFile(
    join(tauri, "tauri.conf.json"),
    JSON.stringify({
      productName: "Situate",
      version: "0.1.0",
      identifier: "com.getsituate.app",
    }),
  );
  return { directory, root, tauri };
}

async function launch(fixture, { root, tauri, directory }, env, marker = 0) {
  await writeFile(
    join(tauri, "src/main.rs"),
    `fn main() {
      assert!(std::env::var_os("${identityVariable}").is_none());
      println!("pid={} arg={} path={} build=${marker}", std::process::id(), std::env::args().nth(1).unwrap(), std::env::current_exe().unwrap().display());
    }\n`,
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
    { cwd: tauri, env, stdio: ["ignore", "pipe", "pipe"] },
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
  const profile = join(
    root,
    "../target/desktop-dev",
    fixture.profile ?? "",
    "debug",
  );
  const bundle = join(profile, "bundle/macos", `${fixture.name}.app`);
  return { code, output, pid: child.pid, profile, bundle };
}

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
    { skip: !macos, timeout: 30000 },
    async (t) => {
      const p = await project(t);
      await writeFile(
        join(p.directory, ".env"),
        `${identityVariable}=invalid\n`,
        { mode: 0o600 },
      );
      const { code, output, pid, profile, bundle } = await launch(fixture, p, {
        ...process.env,
        [identityVariable]: "",
      });
      assert.equal(code, 0, output);
      assert.ok(output.includes(`pid=${pid} arg=an argument`), output);
      assert.ok(
        output.includes(`${fixture.name}.app/Contents/MacOS/situate-client`),
        output,
      );
      await assert.rejects(access(join(profile, "situate-client")), {
        code: "ENOENT",
      });
      const info = JSON.parse(
        execFileSync(
          "/usr/bin/plutil",
          ["-convert", "json", "-o", "-", join(bundle, "Contents/Info.plist")],
          { encoding: "utf8" },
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

test(
  "an explicitly selected certificate must sign the bundle before it can run",
  { skip: !macos, timeout: 30000 },
  async (t) => {
    const p = await project(t);
    const environment = { ...process.env };
    delete environment.CI;
    delete environment[identityVariable];
    const fingerprint = "a".repeat(40);
    await writeFile(
      join(p.directory, ".env"),
      `${identityVariable}=${fingerprint}\n`,
      { mode: 0o600 },
    );
    const { code, output } = await launch(
      { name: "Situate dev signing fixture" },
      p,
      environment,
    );
    assert.notEqual(code, 0);
    assert.match(output, /Could not sign and verify the macOS development app/);
    assert.ok(!output.includes(fingerprint));
    assert.ok(!output.includes("arg=an argument"));
  },
);

test(
  "invalid developer signing selectors are rejected without starting the app",
  { skip: !macos, timeout: 30000 },
  async (t) => {
    const p = await project(t);
    const { code, output } = await launch(
      { name: "Situate dev signing fixture" },
      p,
      {
        ...process.env,
        [identityVariable]: "Developer ID Application: Example",
      },
    );
    assert.notEqual(code, 0);
    assert.match(output, /must be a SHA-1 certificate fingerprint/);
    assert.ok(!output.includes("Developer ID Application: Example"));
    assert.ok(!output.includes("arg=an argument"));
  },
);

test(
  "a development certificate keeps the same requirement across rebuilds without crossing profile identities",
  {
    skip: !macos || !process.env.SITUATE_TEST_MACOS_DEV_SIGNING_IDENTITY,
    timeout: 90000,
  },
  async (t) => {
    const p = await project(t);
    const env = {
      ...process.env,
      [identityVariable]: process.env.SITUATE_TEST_MACOS_DEV_SIGNING_IDENTITY,
    };
    delete env.SITUATE_TEST_MACOS_DEV_SIGNING_IDENTITY;
    const primary = {
      name: "Situate dev signing fixture (1)",
      profile: "primary",
      version: "2026.12.4",
    };
    const secondary = {
      ...primary,
      name: "Situate dev signing fixture (2)",
      profile: "secondary",
    };
    const signed = async (fixture, marker) => {
      const { code, output, bundle } = await launch(fixture, p, env, marker);
      assert.equal(code, 0, output);
      assert.match(output, new RegExp(`arg=an argument .* build=${marker}`));
      const result = spawnSync(
        "/usr/bin/codesign",
        ["-d", "-r-", "--verbose=4", bundle],
        { encoding: "utf8" },
      );
      assert.equal(result.status, 0, result.stderr);
      const info = result.stdout + result.stderr;
      const requirement = info.match(/^designated => (.+)$/m)?.[1];
      const hash = info.match(/^CDHash=(\w+)$/m)?.[1];
      assert.ok(requirement && hash);
      assert.doesNotMatch(requirement, /\bcdhash\b/i);
      return { requirement, hash, bundle };
    };
    const first = await signed(primary, 1);
    const rebuilt = await signed(primary, 2);
    const other = await signed(secondary, 3);
    assert.notEqual(rebuilt.hash, first.hash);
    assert.equal(rebuilt.requirement, first.requirement);
    assert.notEqual(other.requirement, first.requirement);
    execFileSync("/usr/bin/codesign", [
      "--verify",
      "-R",
      `=${first.requirement}`,
      rebuilt.bundle,
    ]);
    assert.notEqual(
      spawnSync("/usr/bin/codesign", [
        "--verify",
        "-R",
        `=${first.requirement}`,
        other.bundle,
      ]).status,
      0,
    );
  },
);
