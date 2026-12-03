import assert from "node:assert/strict";
import { mkdirSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { buildIosBetaArchive } from "../client/scripts/ios-release-archive.mjs";
import {
  exportVerifiedIosBeta,
  withIosDistributionSigning,
} from "../client/scripts/ios-testflight-signing.mjs";
import { uploadIosTestFlight } from "../client/scripts/ios-testflight-upload.mjs";
import { SHELL_BETA_BUNDLE } from "../client/scripts/ios-shell-worker-project.mjs";
import { canonical } from "./release-catalog.mjs";
import { verifyReleaseInputs } from "./release-inputs.mjs";
import { validateReservation } from "./release-reservation.mjs";
import { atomicJson, digest, readOperation } from "./pipeline-state.mjs";

const env = process.env;
assert.equal(env.GITHUB_REPOSITORY, "getsituate/situate");
assert.equal(env.GITHUB_REF, "refs/heads/main");
assert.equal(env.GITHUB_REF_PROTECTED, "true");
assert.equal(env.GITHUB_EVENT_NAME, "push");
assert.equal(env.RUNNER_ENVIRONMENT, "github-hosted");
assert.equal(
  env.GITHUB_WORKFLOW_REF,
  "getsituate/situate/.github/workflows/release-macos.yml@refs/heads/main",
);
for (const name of ["GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT"])
  assert.match(env[name], /^[1-9][0-9]*$/u);
assert.match(env.GITHUB_SHA, /^[a-f0-9]{40}$/u);
const root = process.cwd();
const operation = readOperation(
  root,
  `actions-${env.GITHUB_RUN_ID}-${env.GITHUB_RUN_ATTEMPT}`,
);
assert.equal(operation.plan.source, env.GITHUB_SHA);
assert(operation.stages.every(({ status }) => status === "passed"));
assert.equal(
  operation.stages.at(-1)?.name,
  "github",
  "The source-bound release has not been created.",
);
const { sourceRevision, version, buildNumber, generatedInputDigest } =
  validateReservation(operation.reservation);
assert.equal(sourceRevision, env.GITHUB_SHA);
const { manifestFile, catalogFile } = operation.stages.find(
  ({ name }) => name === "inputs",
).output;
const bytes = readFileSync(manifestFile, "utf8");
assert.equal(digest(bytes), generatedInputDigest);
const manifest = JSON.parse(bytes);
verifyReleaseInputs(manifest, readFileSync(catalogFile, "utf8"));
assert.equal(manifest.source, sourceRevision);
assert.equal(manifest.version, version);
assert.equal(manifest.build, buildNumber);

const client = resolve(root, "client");
const candidate = join(env.RUNNER_TEMP, "ios-testflight");
const candidateReceipt = join(candidate, "candidate.json");
if (process.argv[2] === "upload") {
  const ipa = join(candidate, "export", "Situate.ipa");
  const sha256 = digest(readFileSync(ipa));
  assert.deepEqual(JSON.parse(readFileSync(candidateReceipt, "utf8")), {
    sourceRevision,
    version,
    buildNumber,
    sha256,
    signed: true,
    bundleId: SHELL_BETA_BUNDLE,
  });
  const result = await uploadIosTestFlight({
    client,
    ipa,
    version,
    buildNumber,
    sha256,
    sourceRevision,
    environment: env,
    journal: candidate,
    signal: AbortSignal.timeout(8 * 60_000),
  });
  console.log(
    `TestFlight upload accepted: ${result.version} (${result.buildNumber}). Apple processing and internal distribution are separate.`,
  );
  process.exit(0);
}
assert.equal(process.argv[2], "build");
const kit = process.argv[3];
const environment = Object.fromEntries(
  Object.entries(env).filter(([key]) =>
    /^(PATH|HOME|USER|LOGNAME|TMPDIR|LANG|LC_.+|DEVELOPER_DIR|RUSTUP_HOME|CARGO_HOME|VOLTA_HOME|CI|GITHUB_ACTIONS|SITUATE_COORDINATED_WORKTREE)$/.test(
      key,
    ),
  ),
);
Object.assign(environment, {
  SITUATE_RELEASE_HISTORY_FILE: catalogFile,
  SITUATE_RELEASE_HISTORY_SHA256: manifest.history.contentSha256,
  SITUATE_MIGRATION_MINIMUM_VERSIONS: canonical(
    manifest.migrationMinimumVersions ?? {},
  ),
});
const signal = AbortSignal.timeout(35 * 60_000);
const build = { client, kit, version, build: buildNumber, environment, signal };
mkdirSync(candidate, { mode: 0o700 });
const ipa = await withIosDistributionSigning(
  { environment: env, buildEnvironment: environment, signal },
  async (signing) =>
    exportVerifiedIosBeta({
      ...build,
      archive: await buildIosBetaArchive({ ...build, signing }),
      output: join(candidate, "export"),
      signing,
    }),
);
atomicJson(candidateReceipt, {
  sourceRevision,
  version,
  buildNumber,
  sha256: digest(readFileSync(ipa)),
  signed: true,
  bundleId: SHELL_BETA_BUNDLE,
});
