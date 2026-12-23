import assert from "node:assert/strict";
import test from "node:test";
import { iosSyncNamespace } from "./ios-release-archive.mjs";
import { generateKeyPairSync } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  validateIosDistributionProfile,
  withIosDistributionSigning,
} from "./ios-testflight-signing.mjs";
import {
  assertFirstIosUpload,
  uploadIosTestFlight,
} from "./ios-testflight-upload.mjs";

test("TestFlight requires the same canonical service namespace as macOS", () => {
  const valid = "ab".repeat(32);
  assert.equal(
    iosSyncNamespace({ SITUATE_SYNC_SERVICE_NAMESPACE: valid }),
    valid,
  );
  for (const value of [
    undefined,
    "",
    valid.toUpperCase(),
    valid.slice(1),
    valid + "\n",
  ]) {
    assert.throws(
      () => iosSyncNamespace({ SITUATE_SYNC_SERVICE_NAMESPACE: value }),
      /SITUATE_SYNC_SERVICE_NAMESPACE/,
    );
  }
});

const team = "AAAAAAAAAA";
const app = "com.getsituate.app";
const worker = `${app}.shell-worker`;
const uuid = "00000000-0000-4000-8000-000000000001";
const now = Date.parse("2026-01-01T12:00:00Z");

function profile(identifier) {
  return {
    uuid,
    expires: "2027-01-01T12:00:00Z",
    teams: [team],
    platforms: ["iOS"],
    deviceProvisioning: false,
    entitlements: {
      "application-identifier": `${team}.${identifier}`,
      "com.apple.developer.team-identifier": team,
      "beta-reports-active": true,
      "get-task-allow": false,
    },
  };
}

test("iOS distribution requires separate live App Store profiles for the app and worker", () => {
  assert.equal(
    validateIosDistributionProfile(profile(app), app, team, now),
    uuid,
  );
  assert.equal(
    validateIosDistributionProfile(profile(worker), worker, team, now),
    uuid,
  );
  assert.throws(
    () => validateIosDistributionProfile(profile(app), worker, team, now),
    /shell-worker/,
  );
  assert.throws(
    () =>
      validateIosDistributionProfile(
        { ...profile(app), expires: "2026-01-01T12:00:00Z" },
        app,
        team,
        now,
      ),
    /expired/,
  );
  assert.throws(
    () =>
      validateIosDistributionProfile(
        { ...profile(app), deviceProvisioning: true },
        app,
        team,
        now,
      ),
    /App Store distribution/,
  );
  const development = profile(app);
  development.entitlements["get-task-allow"] = true;
  assert.throws(() =>
    validateIosDistributionProfile(development, app, team, now),
  );
});

test("iOS distribution signing does not register credentials on a non-hosted Mac", async () => {
  await assert.rejects(
    withIosDistributionSigning({ environment: {} }, () =>
      assert.fail("Signed locally"),
    ),
    /GitHub-hosted CI/,
  );
});

test("hosted iOS delivery refuses to build without the distribution key", async () => {
  const environment = {
    CI: "true",
    GITHUB_ACTIONS: "true",
    RUNNER_ENVIRONMENT: "github-hosted",
    APPLE_TEAM_ID: team,
  };
  await assert.rejects(
    withIosDistributionSigning({ environment }, () =>
      assert.fail("Built without a distribution key"),
    ),
    /Set APPLE_IOS_DISTRIBUTION_P12_BASE64/,
  );
});

test("TestFlight only accepts an unused build identity or a single empty upload slot", () => {
  const build = { version: "2026.1.1", buildNumber: "1.0.2" };
  const slot = {
    attributes: {
      cfBundleShortVersionString: build.version,
      cfBundleVersion: build.buildNumber,
      platform: "IOS",
      state: { state: "AWAITING_UPLOAD", errors: [], warnings: [], infos: [] },
      uploadedDate: null,
    },
  };
  assert.doesNotThrow(() => assertFirstIosUpload([], [], build));
  assert.doesNotThrow(() => assertFirstIosUpload([], [slot], build));
  assert.throws(() => assertFirstIosUpload([{}], [], build), /already has/);
  assert.throws(
    () => assertFirstIosUpload([], [slot, slot], build),
    /already has/,
  );
  assert.throws(
    () =>
      assertFirstIosUpload(
        [],
        [{ attributes: { ...slot.attributes, uploadedDate: "2026-01-01" } }],
        build,
      ),
    /already has/,
  );
  assert.throws(
    () =>
      assertFirstIosUpload(
        [],
        [
          {
            attributes: {
              ...slot.attributes,
              state: { ...slot.attributes.state, state: "PROCESSING" },
            },
          },
        ],
        build,
      ),
    /already has/,
  );
});

test("an interrupted TestFlight upload leaves an intent and never submits the same package again", async (t) => {
  const journal = mkdtempSync(join(tmpdir(), "situate-upload-test-"));
  t.after(() => rmSync(journal, { recursive: true, force: true }));
  const apiKey = generateKeyPairSync("ec", {
    namedCurve: "prime256v1",
    privateKeyEncoding: { type: "pkcs8", format: "pem" },
    publicKeyEncoding: { type: "spki", format: "pem" },
  }).privateKey;
  const appId = "6820457443";
  const routes = new Map([
    [`/v1/apps/${appId}`, { id: appId, attributes: { bundleId: app } }],
    ["/v1/builds", []],
    [`/v1/apps/${appId}/buildUploads`, []],
    [
      `/v1/apps/${appId}/betaGroups`,
      [{ attributes: { isInternalGroup: true, hasAccessToAllBuilds: true } }],
    ],
  ]);
  t.mock.method(globalThis, "fetch", async (url) => {
    assert.equal(url.origin, "https://api.appstoreconnect.apple.com");
    assert(routes.has(url.pathname));
    return Response.json({ data: routes.get(url.pathname) });
  });
  const ipa = join(journal, "Situate.ipa");
  const submissions = [];
  const options = {
    client: journal,
    ipa,
    version: "2026.1.1",
    buildNumber: "1.0.2",
    sha256: "a".repeat(64),
    sourceRevision: "b".repeat(40),
    journal,
    signal: new AbortController().signal,
    environment: {
      CI: "true",
      APPLE_API_KEY: "TESTKEY123",
      APPLE_API_ISSUER: uuid,
      APPLE_API_PRIVATE_KEY: apiKey,
    },
    execute(command, args, { env }) {
      submissions.push({
        command,
        arguments: args.slice(0, 3),
        keyPassedInEnvironment: Object.hasOwn(env, "APPLE_API_PRIVATE_KEY"),
        intentSha256: JSON.parse(
          readFileSync(join(journal, "upload-intent.json"), "utf8"),
        ).sha256,
      });
      throw new Error("Synthetic lost delivery response");
    },
  };
  await assert.rejects(
    uploadIosTestFlight(options),
    /did not confirm delivery/,
  );
  assert.equal(
    JSON.parse(readFileSync(join(journal, "upload-outcome.json"), "utf8"))
      .status,
    "unknown",
  );
  await assert.rejects(uploadIosTestFlight(options), /already attempted/);
  assert.deepEqual(submissions, [
    {
      command: "/usr/bin/xcrun",
      arguments: ["altool", "--upload-package", ipa],
      keyPassedInEnvironment: false,
      intentSha256: options.sha256,
    },
  ]);
});
