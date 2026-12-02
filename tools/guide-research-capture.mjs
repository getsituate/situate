import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import {
  copyFile,
  mkdir,
  mkdtemp,
  readFile,
  rm,
  writeFile,
} from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { createNativeVmRun } from "./native-vm.mjs";

const repo = fileURLToPath(new URL("../", import.meta.url));
const scripts = "client/scripts/";
const archiveHash =
  "e68d4fff6b39b8bbef6b7e5b77e0e80650702e2e3dc12013032ee4e53bfc924c";
const files = [
  ...[
    "guide-research-guest.mjs",
    "guide-research-disclosure.swift",
    "guide-capture-profile.mjs",
    "guide-research-provider.mjs",
    "agent-e2e-fixture.mjs",
    "agent-e2e-provider.mjs",
    "final-artifact-journeys.mjs",
    "qualification-accessibility.mjs",
    "native-desktop-session.mjs",
    "native-smoke-runtime.mjs",
    "screenshot-native.mjs",
    "window-info.swift",
  ].map((file) => scripts + file),
  "tools/run-coordinated.mjs",
  "client/app/src-tauri/tests/support/onboarding-source.json",
  "client/app/src-tauri/tests/support/onboarding-source.md",
];

const [archive, ...extra] = process.argv.slice(2);
assert(
  archive && extra.length === 0,
  "Usage: node tools/guide-research-capture.mjs <2026.12.3 public app.tar.gz>",
);
assert.notEqual(
  process.env.SITUATE_NATIVE_EXECUTOR,
  "local",
  "Guide capture requires the owned macOS VM, not the host desktop",
);
const bytes = await readFile(resolve(archive));
assert.equal(
  createHash("sha256").update(bytes).digest("hex"),
  archiveHash,
  "Not the published macOS 2026.12.3 app archive",
);
const controller = new AbortController();
const stop = () => controller.abort(new Error("Guide capture cancelled"));
for (const name of ["SIGINT", "SIGTERM", "SIGHUP"]) process.on(name, stop);
const stage = await mkdtemp(join(tmpdir(), "situate-guide-research-"));
let vm;
try {
  await writeFile(join(stage, "release.tar.gz"), bytes, { mode: 0o600 });
  for (const file of files) {
    const destination = join(stage, file);
    await mkdir(dirname(destination), { recursive: true });
    await copyFile(join(repo, file), destination);
  }
  vm = await createNativeVmRun({ signal: controller.signal });
  await vm.upload(stage);
  const code = await vm.execute({
    entrypoint: scripts + "guide-research-guest.mjs",
    timeoutMs: 480_000,
  });
  const outputParent = join(repo, "client/test-results/guide-captures");
  await mkdir(outputParent, { recursive: true });
  const output = await mkdtemp(join(outputParent, "live-research."));
  console.log(`Guide capture output: ${output}`);
  const artifacts =
    code === 0
      ? ["evidence.json", "note.png", "search-history.png"]
      : ["diagnostic.json"];
  for (const name of artifacts)
    await writeFile(join(output, name), await vm.readArtifact(name), {
      mode: 0o600,
      flag: "wx",
    });
  await vm.cleanup();
  vm = undefined;
  process.exitCode = code;
} finally {
  await rm(stage, { recursive: true, force: true });
  if (vm) console.error(`Guest run retained for inspection: ${vm.root}`);
}
