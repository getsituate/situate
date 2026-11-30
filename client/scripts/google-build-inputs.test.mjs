import assert from "node:assert/strict";
import {
  existsSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import {
  googleBuildInputs,
  requireGoogleBuildInputs,
  withGoogleBuildInputs,
} from "./google-build-inputs.mjs";

const id = "SITUATE_GOOGLE_TEST_CLIENT_ID";
const secret = "SITUATE_GOOGLE_TEST_CLIENT_SECRET";
const legacyId = "SITUATE_GMAIL_TEST_CLIENT_ID";
const legacySecret = "SITUATE_GMAIL_TEST_CLIENT_SECRET";

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), "google-build-inputs-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  return root;
}

test("local builds read only the two private dotenv inputs and preserve explicit empty values", (t) => {
  const root = fixture(t);
  writeFileSync(
    join(root, ".env"),
    `${id}='synthetic-client'\n${secret}=synthetic-desktop\nOTHER_SECRET=not-forwarded\n`,
    { mode: 0o600 },
  );
  assert.deepEqual(googleBuildInputs(root, {}), [
    "synthetic-client",
    "synthetic-desktop",
  ]);
  assert.deepEqual(
    googleBuildInputs(root, { [id]: "", OTHER_SECRET: "not-forwarded" }),
    ["", "synthetic-desktop"],
  );
});

test("CI uses only explicit inputs even when a local dotenv file exists", (t) => {
  const root = fixture(t);
  writeFileSync(
    join(root, ".env"),
    `${id}=local-id\n${secret}=local-secret\n`,
    { mode: 0o600 },
  );
  assert.deepEqual(googleBuildInputs(root, { CI: "true" }), ["", ""]);
  assert.deepEqual(
    googleBuildInputs(root, {
      CI: "true",
      [id]: "hosted-id",
      [secret]: "hosted-secret",
    }),
    ["hosted-id", "hosted-secret"],
  );
});

test("a local Gmail pair still works and is not mixed with a new Google input", (t) => {
  const root = fixture(t);
  writeFileSync(
    join(root, ".env"),
    `${legacyId}=legacy-id\n${legacySecret}=legacy-secret\n`,
    { mode: 0o600 },
  );
  assert.deepEqual(googleBuildInputs(root, {}), ["legacy-id", "legacy-secret"]);
  assert.deepEqual(googleBuildInputs(root, { [id]: "new-id" }), ["new-id", ""]);
  assert.deepEqual(googleBuildInputs(root, { [id]: "", [secret]: "" }), [
    "",
    "",
  ]);
});

for (const releaseEnvironment of ["macos-release", "windows-release"]) {
  test(`${releaseEnvironment} accepts the old pair until a new GitHub setting is supplied`, () => {
    const environment = {
      GITHUB_ACTIONS: "true",
      [id]: "",
      [secret]: "",
      [legacyId]: "old-id",
      [legacySecret]: "old-secret",
    };
    assert.deepEqual(
      requireGoogleBuildInputs(environment, releaseEnvironment),
      ["old-id", "old-secret"],
    );
    assert.throws(
      () =>
        requireGoogleBuildInputs(
          { ...environment, [id]: "new-id" },
          releaseEnvironment,
        ),
      /Google sign-in configuration is required/,
    );
    assert.throws(
      () =>
        requireGoogleBuildInputs(
          { ...environment, [secret]: "new-secret" },
          releaseEnvironment,
        ),
      /Google sign-in configuration is required/,
    );
    assert.deepEqual(
      requireGoogleBuildInputs(
        { ...environment, [id]: "new-id", [secret]: "new-secret" },
        releaseEnvironment,
      ),
      ["new-id", "new-secret"],
    );
  });
}

test("release builds receive a private temporary file and bypass shared compiler caches", async (t) => {
  const root = fixture(t);
  let path;
  await assert.rejects(
    withGoogleBuildInputs(
      root,
      ["synthetic-id", "synthetic-desktop"],
      (environment) => {
        path = environment.SITUATE_GOOGLE_BUILD_INPUT;
        assert.deepEqual(JSON.parse(readFileSync(path, "utf8")), [
          "synthetic-id",
          "synthetic-desktop",
        ]);
        if (process.platform !== "win32")
          assert.equal(statSync(path).mode & 0o777, 0o600);
        assert.equal(environment[secret], undefined);
        assert.equal(environment.RUSTC_WRAPPER, "");
        assert.equal(environment.RUSTC_WORKSPACE_WRAPPER, "");
        throw new Error("synthetic build interruption");
      },
    ),
    /synthetic build interruption/,
  );
  assert.equal(existsSync(path), false);
});
