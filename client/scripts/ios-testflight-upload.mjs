import assert from "node:assert/strict";
import { sign } from "node:crypto";
import { existsSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import {
  loadAppleCredentials,
  withAppleCredentials,
} from "./apple-credentials.mjs";
import { run } from "./ios-xcode.mjs";
import { SHELL_BETA_BUNDLE } from "./ios-shell-worker-project.mjs";

const appId = "6820457443";

export function assertFirstIosUpload(
  builds,
  uploads,
  { version, buildNumber },
) {
  const awaitingFirstUpload =
    uploads.length === 1 &&
    uploads.every(
      ({ attributes }) =>
        attributes.cfBundleShortVersionString === version &&
        attributes.cfBundleVersion === buildNumber &&
        attributes.platform === "IOS" &&
        attributes.state?.state === "AWAITING_UPLOAD" &&
        attributes.uploadedDate === null &&
        ["errors", "warnings", "infos"].every(
          (field) => attributes.state[field]?.length === 0,
        ),
    );
  assert(
    builds.length === 0 && (uploads.length === 0 || awaitingFirstUpload),
    "App Store Connect already has a build or a submitted upload for this Apple build number.",
  );
}

export async function uploadIosTestFlight({
  client,
  ipa,
  version,
  buildNumber,
  sha256,
  sourceRevision,
  environment,
  journal,
  signal,
  execute = run,
}) {
  assert(
    !existsSync(join(journal, "upload-intent.json")),
    "An upload was already attempted. Inspect App Store Connect before attempting it again.",
  );
  const env = { ...environment, APPLE_APP_ID: appId };
  const {
    APPLE_API_KEY: kid,
    APPLE_API_ISSUER: iss,
    APPLE_API_PRIVATE_KEY: key,
  } = loadAppleCredentials({ root: client, environment: env, upload: true });
  assert(
    kid && iss && key,
    "App Store Connect upload credentials are required.",
  );
  const opts = Object.fromEntries(
    ["PATH", "HOME", "TMPDIR", "LANG", "DEVELOPER_DIR"]
      .filter((name) => Object.hasOwn(env, name))
      .map((name) => [name, env[name]]),
  );
  const encode = (value) =>
    Buffer.from(JSON.stringify(value)).toString("base64url");
  const iat = Math.floor(Date.now() / 1000);
  const unsigned = `${encode({ alg: "ES256", kid, typ: "JWT" })}.${encode({ iss, iat, exp: iat + 900, aud: "appstoreconnect-v1" })}`;
  const token = `${unsigned}.${sign("sha256", Buffer.from(unsigned), { key, dsaEncoding: "ieee-p1363" }).toString("base64url")}`;
  const get = async (path, params) => {
    const url = new URL(path, "https://api.appstoreconnect.apple.com");
    for (const [name, value] of Object.entries(params))
      url.searchParams.set(name, value);
    const response = await fetch(url, {
      headers: { Authorization: `Bearer ${token}` },
      redirect: "error",
      signal: AbortSignal.any([signal, AbortSignal.timeout(25000)]),
    });
    assert(
      response.ok,
      `App Store Connect lookup failed (HTTP ${response.status}).`,
    );
    const body = await response.json();
    assert(
      !body.links?.next,
      "App Store Connect returned an incomplete lookup.",
    );
    return body.data;
  };
  const buildFilters = {
    "filter[app]": appId,
    "filter[version]": buildNumber,
    limit: "3",
  };
  const uploadFilters = {
    "filter[platform]": "IOS",
    "filter[cfBundleShortVersionString]": version,
    "filter[cfBundleVersion]": buildNumber,
    "fields[buildUploads]":
      "cfBundleShortVersionString,cfBundleVersion,state,platform,uploadedDate",
    limit: "3",
  };
  const [app, builds, uploads, groups] = await Promise.all([
    get(`/v1/apps/${appId}`, { "fields[apps]": "bundleId" }),
    get("/v1/builds", buildFilters),
    get(`/v1/apps/${appId}/buildUploads`, uploadFilters),
    get(`/v1/apps/${appId}/betaGroups`, {
      "fields[betaGroups]": "isInternalGroup,hasAccessToAllBuilds",
      limit: "100",
    }),
  ]);
  assert.equal(app.id, appId);
  assert.equal(app.attributes.bundleId, SHELL_BETA_BUNDLE);
  assert(
    groups.some(
      ({ attributes }) =>
        attributes.isInternalGroup === true &&
        attributes.hasAccessToAllBuilds === true,
    ),
    "Enable automatic distribution for an internal TestFlight group before uploading.",
  );
  assertFirstIosUpload(builds, uploads, { version, buildNumber });
  const once = (name, value) =>
    writeFileSync(join(journal, name), `${JSON.stringify(value)}\n`, {
      flag: "wx",
      mode: 0o600,
    });
  return withAppleCredentials(
    { root: client, environment: env, upload: true },
    async ({ appStoreConnect }) => {
      const identity = { appId, version, buildNumber, sourceRevision, sha256 };
      signal.throwIfAborted();
      once("upload-intent.json", {
        ...identity,
        startedAt: new Date().toISOString(),
      });
      let output;
      try {
        output = await execute(
          "/usr/bin/xcrun",
          [
            "altool",
            "--upload-package",
            ipa,
            "--api-key",
            appStoreConnect.apiKeyId,
            "--api-issuer",
            appStoreConnect.apiIssuerId,
            "--output-format",
            "json",
          ],
          {
            cwd: journal,
            env: {
              ...opts,
              API_PRIVATE_KEYS_DIR: dirname(appStoreConnect.apiKeyPath),
            },
            signal,
            capture: true,
          },
        );
      } catch {
        once("upload-outcome.json", { ...identity, status: "unknown" });
        throw new Error(
          "TestFlight upload did not confirm delivery. Inspect App Store Connect before attempting it again.",
        );
      }
      let summary;
      try {
        summary = JSON.parse(output);
      } catch {
        /* Older altool versions print normal text. */
      }
      const deliveryId =
        summary?.["delivery-uuid"] ??
        summary?.["delivery-id"] ??
        summary?.deliveryId;
      const recorded = await get(
        `/v1/apps/${appId}/buildUploads`,
        uploadFilters,
      ).catch(() => []);
      const appleState = recorded.find(
        ({ attributes }) => typeof attributes.uploadedDate === "string",
      )?.attributes.state?.state;
      const result = {
        ...identity,
        status: "delivered",
        ...(/^[A-Z_]{1,64}$/.test(appleState ?? "") ? { appleState } : {}),
        deliveredAt: new Date().toISOString(),
        ...(/^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/i.test(
          deliveryId ?? "",
        )
          ? { deliveryId }
          : {}),
      };
      once("upload-outcome.json", result);
      return result;
    },
  );
}
