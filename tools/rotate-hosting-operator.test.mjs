import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { authorize, target } from "./rotate-hosting-operator.mjs";

const key = (letter) => "ssh-ed25519 " + letter.repeat(68);
const revision = "a".repeat(40);
const grant = {
  actor: "12",
  revision,
  expires: 2000,
  server: "42",
  ca: key("a"),
  next: key("b"),
};
const env = {
  GITHUB_REPOSITORY: "getsituate/situate",
  GITHUB_EVENT_NAME: "workflow_dispatch",
  GITHUB_REF: "refs/heads/main",
  GITHUB_REF_PROTECTED: "true",
  GITHUB_RUN_ATTEMPT: "1",
  GITHUB_ACTOR_ID: "12",
  GITHUB_SHA: revision,
  HOSTING_ROTATION: JSON.stringify(grant),
};

test("rotation requires the approved actor, protected tip and unexpired grant", () => {
  assert.deepEqual(target(env, revision, 1000), grant);
  assert.throws(() => target(env, revision, 2000));
  assert.throws(() => target(env, "b".repeat(40), 1000));
  for (const name of Object.keys(env))
    assert.throws(() => target({ ...env, [name]: "invalid" }, revision, 1000));
  for (const diff of [
    { server: "1;2" },
    { next: grant.ca },
    { next: key("b") + "\nextra" },
    { expires: 4000000 },
  ])
    assert.throws(() =>
      target(
        { ...env, HOSTING_ROTATION: JSON.stringify({ ...grant, ...diff }) },
        revision,
        1000,
      ),
    );
});

test(
  "only the sole current login can add a successor; verification never writes",
  { skip: process.platform === "win32" },
  () => {
    const cwd = mkdtempSync(join(tmpdir(), "operator-test-"));
    const file = join(cwd, ".ssh", "authorized_keys");
    const old = key("c");
    const next = grant.next;
    const apply = (current) =>
      spawnSync("python3", ["-I", "-c", authorize], {
        cwd,
        input: JSON.stringify([current, next]),
      }).status;
    try {
      mkdirSync(join(cwd, ".ssh"));
      for (const content of [old, old + "\n"]) {
        writeFileSync(file, content, { mode: 0o600 });
        assert.notEqual(apply(next), 0);
        assert.notEqual(apply(key("d")), 0);
        assert.equal(readFileSync(file, "utf8"), content);
        assert.equal(apply(old), 0);
        assert.notEqual(apply(old), 0);
        assert.equal(apply(next), 0);
        assert.equal(readFileSync(file, "utf8"), old + "\n" + next + "\n");
      }
    } finally {
      rmSync(cwd, { recursive: true, force: true });
    }
  },
);
