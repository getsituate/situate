import assert from "node:assert/strict";
import { X509Certificate } from "node:crypto";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import {
  isHostedSigningEnvironment,
  withSigningKeychain,
} from "./apple-credentials.mjs";
import { verifyIosBetaBundle } from "./ios-release-archive.mjs";
import { SHELL_BETA_BUNDLE } from "./ios-shell-worker-project.mjs";
import { run } from "./ios-xcode.mjs";

const targets = [SHELL_BETA_BUNDLE, `${SHELL_BETA_BUNDLE}.shell-worker`];
const keychainEntitlements = [
  "application-identifier",
  "com.apple.developer.team-identifier",
  "keychain-access-groups",
  "get-task-allow",
  "beta-reports-active",
];

export function validateIosDistributionProfile(
  profile,
  identifier,
  team,
  now = Date.now(),
) {
  assert(targets.includes(identifier) && /^[A-Z0-9]{10}$/.test(team));
  assert(
    /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/i.test(profile.uuid ?? ""),
  );
  assert(
    Date.parse(profile.expires) > now,
    "iOS provisioning profile has expired",
  );
  assert(profile.teams.includes(team) && profile.platforms.includes("iOS"));
  assert(
    !profile.deviceProvisioning,
    "iOS profile is not for App Store distribution",
  );
  const entitlements = profile.entitlements;
  assert.equal(entitlements["application-identifier"], `${team}.${identifier}`);
  assert.equal(entitlements["com.apple.developer.team-identifier"], team);
  assert.equal(entitlements["beta-reports-active"], true);
  assert.equal(entitlements["get-task-allow"] ?? false, false);
  return profile.uuid;
}

async function provisioningProfile(file, decoded, options) {
  await run("/usr/bin/security", ["cms", "-D", "-i", file, "-o", decoded], {
    ...options,
    capture: true,
  });
  return JSON.parse(
    await run(
      "python3",
      [
        "-c",
        `import hashlib,json,plistlib,sys
with open(sys.argv[1], 'rb') as f: p=plistlib.load(f)
print(json.dumps(dict(uuid=p['UUID'],expires=p['ExpirationDate'].isoformat()+'Z',
teams=p['TeamIdentifier'],platforms=p['Platform'],entitlements=p['Entitlements'],
deviceProvisioning='ProvisionedDevices' in p or p.get('ProvisionsAllDevices',False),
certificates=[hashlib.sha256(c).hexdigest().upper() for c in p['DeveloperCertificates']])))`,
        decoded,
      ],
      { ...options, capture: true },
    ),
  );
}

function certificateDigest(certificate) {
  return certificate.fingerprint256.replaceAll(":", "");
}

function base64Secret(environment, name) {
  const encoded = environment[name] ?? "";
  assert(
    encoded.length > 0 && encoded.length < 1_500_000,
    `Set ${name} to the Base64 file contents.`,
  );
  const file = Buffer.from(encoded, "base64");
  assert.equal(
    file.toString("base64") === encoded,
    true,
    `${name} is not valid Base64.`,
  );
  return file;
}

export async function withIosDistributionSigning(
  { environment, buildEnvironment, signal },
  build,
) {
  assert(
    isHostedSigningEnvironment(environment),
    "iOS distribution signing requires GitHub-hosted CI.",
  );
  const team = environment.APPLE_TEAM_ID;
  assert(
    /^[A-Z0-9]{10}$/.test(team ?? ""),
    "Set APPLE_TEAM_ID for iOS signing.",
  );
  base64Secret(environment, "APPLE_IOS_DISTRIBUTION_P12_BASE64");
  assert(
    Object.hasOwn(environment, "APPLE_IOS_DISTRIBUTION_P12_PASSWORD"),
    "Set APPLE_IOS_DISTRIBUTION_P12_PASSWORD.",
  );
  const profileBytes = [
    "APPLE_IOS_APP_PROFILE_BASE64",
    "APPLE_IOS_WORKER_PROFILE_BASE64",
  ].map((name) => base64Secret(environment, name));
  const directory = mkdtempSync(join(tmpdir(), "situate-ios-profiles-"));
  const installed = [];
  const options = { env: buildEnvironment, signal };
  const failures = [];
  let result;
  try {
    const profiles = {};
    const candidates = [];
    const profileHome = join(
      buildEnvironment.HOME,
      "Library/Developer/Xcode/UserData/Provisioning Profiles",
    );
    mkdirSync(profileHome, { recursive: true, mode: 0o700 });
    for (const [i, identifier] of targets.entries()) {
      const file = join(directory, `${identifier}.mobileprovision`);
      writeFileSync(file, profileBytes[i], { flag: "wx", mode: 0o600 });
      const profile = await provisioningProfile(
        file,
        join(directory, `${identifier}.plist`),
        options,
      );
      const uuid = validateIosDistributionProfile(profile, identifier, team);
      profiles[identifier] = uuid;
      candidates.push(profile.certificates);
      const installedPath = join(profileHome, `${uuid}.mobileprovision`);
      writeFileSync(installedPath, profileBytes[i], {
        flag: "wx",
        mode: 0o600,
      });
      installed.push(installedPath);
    }
    result = await withSigningKeychain(
      {
        environment: {
          ...buildEnvironment,
          RUNNER_ENVIRONMENT: environment.RUNNER_ENVIRONMENT,
          APPLE_DEVELOPER_ID_P12_BASE64:
            environment.APPLE_IOS_DISTRIBUTION_P12_BASE64,
          APPLE_DEVELOPER_ID_P12_PASSWORD:
            environment.APPLE_IOS_DISTRIBUTION_P12_PASSWORD,
        },
        registerSearchList: true,
        signal,
      },
      async (keychain) => {
        const output = await run(
          "/usr/bin/security",
          ["find-identity", "-v", "-p", "codesigning", keychain],
          { ...options, capture: true },
        );
        const certificates = await run(
          "/usr/bin/security",
          ["find-certificate", "-a", "-p", keychain],
          { ...options, capture: true },
        );
        const identities = new Set(
          [
            ...output.matchAll(
              /\b([A-F0-9]{40}) "Apple Distribution:[^"\r\n]+"/g,
            ),
          ].map((match) => match[1]),
        );
        const matches = [
          ...certificates.matchAll(
            /-----BEGIN CERTIFICATE-----[\s\S]+?-----END CERTIFICATE-----/g,
          ),
        ]
          .map(([pem]) => new X509Certificate(pem))
          .map((certificate) => ({
            identity: certificate.fingerprint.replaceAll(":", ""),
            certificateSha256: certificateDigest(certificate),
          }))
          .filter(
            ({ identity, certificateSha256 }) =>
              identities.has(identity) &&
              candidates.every((group) => group.includes(certificateSha256)),
          );
        assert.equal(
          matches.length,
          1,
          "The iOS distribution key must be authorized by both profiles.",
        );
        return build({ team, ...matches[0], profiles });
      },
    );
  } catch (error) {
    failures.push(error);
  } finally {
    let cleanupFailed = false;
    for (const path of [...installed, directory]) {
      try {
        rmSync(path, { recursive: path === directory, force: true });
      } catch {
        cleanupFailed = true;
      }
    }
    if (cleanupFailed)
      failures.push(
        new Error("Could not remove temporary iOS signing profiles."),
      );
  }
  if (failures.length > 1)
    throw new AggregateError(
      failures,
      "iOS distribution signing and cleanup failed.",
    );
  if (failures.length) throw failures[0];
  return result;
}

export async function exportVerifiedIosBeta({
  archive,
  output,
  signing,
  kit,
  version,
  build,
  environment,
  signal,
}) {
  const directory = mkdtempSync(join(tmpdir(), "situate-ios-export-"));
  const options = { cwd: directory, env: environment, signal };
  try {
    const json = join(directory, "export.json");
    const plist = join(directory, "ExportOptions.plist");
    writeFileSync(
      json,
      JSON.stringify({
        method: "app-store-connect",
        destination: "export",
        signingStyle: "manual",
        manageAppVersionAndBuildNumber: false,
        testFlightInternalTestingOnly: false,
        teamID: signing.team,
        signingCertificate: signing.identity,
        provisioningProfiles: signing.profiles,
      }),
      { flag: "wx", mode: 0o600 },
    );
    await run(
      "/usr/bin/plutil",
      ["-convert", "xml1", "-o", plist, json],
      options,
    );
    await run(
      "/usr/bin/xcodebuild",
      [
        "-exportArchive",
        "-archivePath",
        archive,
        "-exportPath",
        output,
        "-exportOptionsPlist",
        plist,
      ],
      options,
    );
    const exports = readdirSync(output).filter((name) => name.endsWith(".ipa"));
    assert.deepEqual(exports, ["Situate.ipa"]);
    const ipa = join(output, exports[0]);
    await run("/usr/bin/ditto", ["-x", "-k", ipa, directory], options);
    const payload = join(directory, "Payload");
    assert.deepEqual(readdirSync(payload), ["Situate.app"]);
    const app = join(payload, "Situate.app");
    const worker = join(app, "Extensions", "SituateShellWorker.appex");
    await verifyIosBetaBundle(app, { kit, version, build }, options);
    await run(
      "/usr/bin/codesign",
      ["--verify", "--deep", "--strict", app],
      options,
    );
    for (const [i, bundle] of [app, worker].entries()) {
      const identifier = targets[i];
      const profile = await provisioningProfile(
        join(bundle, "embedded.mobileprovision"),
        join(directory, `profile-${i}.plist`),
        options,
      );
      assert.equal(
        validateIosDistributionProfile(profile, identifier, signing.team),
        signing.profiles[identifier],
      );
      const prefix = join(directory, `signer-${i}-`);
      await run(
        "/usr/bin/codesign",
        ["-d", `--extract-certificates=${prefix}`, bundle],
        options,
      );
      const signer = certificateDigest(
        new X509Certificate(readFileSync(`${prefix}0`)),
      );
      assert.equal(signer, signing.certificateSha256);
      assert(
        profile.certificates.includes(signer),
        "The exported profile does not authorize the signer",
      );
      const entitlementsFile = join(directory, `entitlements-${i}.plist`);
      const entitlements = await run(
        "/usr/bin/codesign",
        ["-d", "--entitlements", ":-", bundle],
        { ...options, capture: true },
      );
      writeFileSync(entitlementsFile, entitlements, {
        flag: "wx",
        mode: 0o600,
      });
      const actual = JSON.parse(
        await run(
          "/usr/bin/plutil",
          ["-convert", "json", "-o", "-", entitlementsFile],
          { ...options, capture: true },
        ),
      );
      assert(
        Object.keys(actual).every((key) => keychainEntitlements.includes(key)),
        "An unapproved iOS entitlement was signed",
      );
      for (const key of [
        "application-identifier",
        "com.apple.developer.team-identifier",
      ])
        assert.equal(actual[key], profile.entitlements[key]);
      assert.equal(actual["get-task-allow"] ?? false, false);
      assert(
        (actual["keychain-access-groups"] ?? []).every(
          (group) => group === `${signing.team}.${identifier}`,
        ),
      );
    }
    return ipa;
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
}
