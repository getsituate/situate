import assert from "node:assert/strict";
import {
  mkdirSync,
  mkdtempSync,
  rmSync,
  truncateSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import test from "node:test";
import {
  dictationDevEnvironment,
  readPinnedModel,
} from "./dictation-dev-source.mjs";
import { tauriDevCommand } from "./tauri-dev.mjs";

test("desktop worktrees reuse the installed model for the pinned revision", (t) => {
  const home = mkdtempSync(join(tmpdir(), "dictation-home-"));
  t.after(() => rmSync(home, { recursive: true, force: true }));
  const cache = join(home, "Library", "Caches", "Situate", "Dictation");
  const source = join(
    home,
    "Library",
    "Application Support",
    "com.getsituate.app",
    "dictation",
  );
  mkdirSync(join(source, "older-revision"), { recursive: true });
  assert.equal(
    dictationDevEnvironment({}, home).SITUATE_DICTATION_MODEL_SOURCE,
    cache,
  );
  const { revision, files } = readPinnedModel();
  assert.equal(revision, "7dd20fe6b1797d35f5e3307e8b1732d9a178edfe");
  assert.equal(files.length, 21);
  const weights = "Encoder.mlmodelc/weights/weight.bin";
  for (const { path, size } of files) {
    for (const root of [cache, source]) {
      if (root === source && path === weights) continue;
      const file = join(root, revision, path);
      mkdirSync(dirname(file), { recursive: true });
      writeFileSync(file, "");
      truncateSync(file, size);
    }
  }
  assert.equal(
    dictationDevEnvironment({}, home).SITUATE_DICTATION_MODEL_SOURCE,
    cache,
  );
  const missing = join(source, revision, weights);
  mkdirSync(dirname(missing), { recursive: true });
  writeFileSync(missing, "interrupted");
  assert.equal(
    dictationDevEnvironment({}, home).SITUATE_DICTATION_MODEL_SOURCE,
    cache,
  );
  truncateSync(missing, 445_187_200);
  const env = dictationDevEnvironment({}, home);
  assert.deepEqual(env, { SITUATE_DICTATION_MODEL_SOURCE: source });
  for (const root of ["/first tree/client/app", "/second tree/client/app"]) {
    const command = tauriDevCommand(root, "http://127.0.0.1:49152", [], env);
    assert.equal(command.env.SITUATE_DICTATION_MODEL_SOURCE, source);
  }
});

test("an explicit model source reaches the build unchanged, including an empty value", () => {
  for (const source of ["/local models/parakeet", ""]) {
    const env = dictationDevEnvironment({
      SITUATE_DICTATION_MODEL_SOURCE: source,
      UNRELATED: "not forwarded",
    });
    assert.deepEqual(env, { SITUATE_DICTATION_MODEL_SOURCE: source });
    const command = tauriDevCommand("/app", "http://127.0.0.1:49152", [], env);
    assert.equal(command.env.SITUATE_DICTATION_MODEL_SOURCE, source);
  }
});
