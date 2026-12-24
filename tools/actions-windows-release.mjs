import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  appendFileSync,
  copyFileSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { setTimeout } from "node:timers/promises";
import { stableWindowsVersion } from "../client/scripts/windows-release.mjs";
import { digest, readOperation } from "./pipeline-state.mjs";
import { canonical } from "./release-catalog.mjs";
import {
  releaseCatalogFile,
  releaseInputsFile,
  verifyReleaseInputs,
} from "./release-inputs.mjs";
import { windowsInstallationPath } from "./pipeline-environment.mjs";

const env = process.env;
assert.equal(env.GITHUB_REPOSITORY, "getsituate/situate");
assert.equal(env.GITHUB_REF, "refs/heads/main");
assert.equal(env.GITHUB_REF_PROTECTED, "true");
assert.equal(env.GITHUB_EVENT_NAME, "push");
assert.equal(
  env.GITHUB_WORKFLOW_REF,
  "getsituate/situate/.github/workflows/release-macos.yml@refs/heads/main",
);
for (const name of ["GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT"])
  assert.match(env[name], /^[1-9][0-9]*$/u);
assert.match(env.GITHUB_SHA, /^[a-f0-9]{40}$/u);
const staging = join(env.RUNNER_TEMP, "windows-release-inputs");
const operationId = `actions-${env.GITHUB_RUN_ID}-${env.GITHUB_RUN_ATTEMPT}`;

const producer = {
  "windows-reservation": "Create GitHub Release",
  "windows-x64": "Build Windows (x64)",
  "windows-arm64": "Build Windows (arm64)",
  "windows-qualification": "Qualify Windows on native ARM64",
};

function ghFailureReason(result) {
  // gh can include signed download URLs in stderr.
  const httpStatus = /\bHTTP ([45]\d{2})\b/u.exec(result.stderr ?? "")?.[1];
  return httpStatus
    ? `HTTP ${httpStatus}`
    : (result.error?.code ?? result.signal ?? `gh exit ${result.status}`);
}

const gh =
  process.platform === "win32"
    ? windowsInstallationPath(env.ProgramFiles, "GitHub CLI", "gh.exe")
    : process.platform === "darwin"
      ? "/opt/homebrew/bin/gh"
      : "/usr/bin/gh";
const attemptJobs = `actions/runs/${env.GITHUB_RUN_ID}/attempts/${env.GITHUB_RUN_ATTEMPT}/jobs?per_page=100`;

function api(path) {
  return spawnSync(gh, ["api", `repos/${env.GITHUB_REPOSITORY}/${path}`], {
    timeout: 30_000,
    encoding: "utf8",
  });
}

function completedJob(name, conclusion) {
  const result = api(attemptJobs);
  assert.equal(
    result.status,
    0,
    `Cannot verify ${name} (${ghFailureReason(result)}).`,
  );
  const matches = JSON.parse(result.stdout).jobs.filter(
    (job) => job.name === name,
  );
  const [job] = matches;
  assert(
    matches.length === 1 &&
      job.status === "completed" &&
      job.conclusion === conclusion &&
      job.head_sha === env.GITHUB_SHA &&
      Number.isSafeInteger(job.id) &&
      job.id > 0,
    `Expected one ${conclusion} job for ${name} in this attempt.`,
  );
  return job;
}

function runnerFailure(job) {
  const annotations = api(`check-runs/${job.id}/annotations?per_page=100`);
  assert.equal(
    annotations.status,
    0,
    `Cannot verify runner loss (${ghFailureReason(annotations)}).`,
  );
  const entries = JSON.parse(annotations.stdout);
  const failures = entries.filter(
    (entry) => entry.annotation_level === "failure",
  );
  if (
    entries.length < 100 &&
    failures.length === 1 &&
    failures[0].path === ".github"
  )
    return failures[0].message;
}

function checkUnassignedCreator() {
  const job = completedJob(producer["windows-reservation"], "cancelled");
  assert(
    job.runner_id === 0 &&
      job.runner_name === "" &&
      job.labels.length === 1 &&
      job.labels[0] === "xcode-27" &&
      Array.isArray(job.steps) &&
      job.steps.length === 0,
    "Retry requires an unassigned release Mac with no steps.",
  );
  assert.equal(
    runnerFailure(job),
    "The job was not acquired by Runner of type hosted even after multiple attempts",
    "GitHub did not confirm an unassigned release Mac.",
  );
}

function checkRunnerLoss() {
  const job = completedJob(producer["windows-qualification"], "failure");
  assert(
    job.steps.some(
      (step) =>
        step.name === "Run ./tools/test-windows-arm64.ps1" &&
        step.status === "in_progress" &&
        step.conclusion === null,
    ) &&
      job.steps.every(
        (step) => step.conclusion === null || step.conclusion === "success",
      ),
    "Retry requires an interrupted Windows ARM64 test step with no recorded failure.",
  );
  assert(
    runnerFailure(job)?.startsWith(
      "The hosted runner lost communication with the server.",
    ),
    "GitHub did not confirm a lost Windows runner.",
  );
}

function checkArtifactProducer(name) {
  const result = api(attemptJobs);
  if (result.status !== 0) return ghFailureReason(result);
  const { jobs } = JSON.parse(result.stdout);
  let job = jobs.find(({ name: title }) => title === producer[name]);
  if (name === "windows-reservation" && job?.conclusion === "cancelled") {
    const gate = jobs.find(({ name }) => name === "create-runner-check");
    if (gate?.status !== "completed") return;
    assert.equal(
      gate.conclusion,
      "success",
      "Release creation cannot be retried.",
    );
    job = jobs.find(({ name }) => name === "create-retry");
  }
  if (name === "windows-qualification") {
    const gate = jobs.find(({ name }) => name === "windows-runner-loss");
    if (gate?.status !== "completed") return;
    if (gate.conclusion !== "skipped") {
      assert.equal(
        gate.conclusion,
        "success",
        "Windows qualification cannot be retried.",
      );
      job = jobs.find(({ name }) => name === "windows-qualification-retry");
    }
  }
  if (job?.status === "completed" && job.conclusion !== "success")
    throw new Error(`${job.name} did not succeed; ${name} is unavailable.`);
}

async function download(name) {
  mkdirSync(staging, { recursive: true });
  const artifact = `${name}-${env.GITHUB_RUN_ATTEMPT}`;
  const minutes = name === "windows-reservation" ? 75 : 240;
  const end = Date.now() + minutes * 60_000;
  let failedDownloads = 0;
  let warnedAboutProducerLookup = false;
  do {
    const path = mkdtempSync(join(staging, `${name}-`));
    const result = spawnSync(
      gh,
      [
        "run",
        "download",
        env.GITHUB_RUN_ID,
        "--repo",
        env.GITHUB_REPOSITORY,
        "--name",
        artifact,
        "--dir",
        path,
      ],
      { timeout: 120_000, encoding: "utf8" },
    );
    if (result.status === 0) return path;
    rmSync(path, { recursive: true, force: true });
    const stderr = result.stderr ?? "";
    if (
      /no (?:valid )?artifacts? (?:found|matches any of the names or patterns provided)/iu.test(
        stderr,
      )
    ) {
      const lookupFailure = checkArtifactProducer(name);
      if (lookupFailure && !warnedAboutProducerLookup) {
        console.warn(
          `Could not check the producer of ${artifact} (${lookupFailure}); still waiting for the artifact.`,
        );
        warnedAboutProducerLookup = true;
      }
      await setTimeout(60_000);
    } else {
      const retryable =
        result.status === 1 || result.error?.code === "ETIMEDOUT";
      if (!retryable || ++failedDownloads >= 3)
        throw new Error(
          `Could not download ${artifact} (${ghFailureReason(result)}).`,
        );
      await setTimeout(15_000);
    }
  } while (Date.now() < end);
  throw new Error(`Timed out waiting for ${artifact}.`);
}

function boundInputs(manifestFile, catalogFile, source, version, inputDigest) {
  const bytes = readFileSync(manifestFile, "utf8");
  assert.equal(digest(bytes), inputDigest, "Release input manifest differs");
  const manifest = JSON.parse(bytes);
  verifyReleaseInputs(manifest, readFileSync(catalogFile, "utf8"));
  assert.equal(manifest.source, source);
  assert.equal(manifest.version, version);
  return {
    SITUATE_RELEASE_HISTORY_FILE: catalogFile,
    SITUATE_RELEASE_HISTORY_SHA256: manifest.history.contentSha256,
    SITUATE_MIGRATION_MINIMUM_VERSIONS: canonical(
      manifest.migrationMinimumVersions ?? {},
    ),
  };
}

switch (process.argv[2]) {
  case "check-unassigned-creator":
    checkUnassignedCreator();
    break;
  case "check-runner-loss":
    checkRunnerLoss();
    break;
  case "reservation": {
    const operation = readOperation(process.cwd(), operationId);
    assert.equal(operation.plan.source, env.GITHUB_SHA);
    const inputs = operation.stages.at(-1);
    assert.equal(inputs?.name, "inputs");
    assert(operation.stages.every(({ status }) => status === "passed"));
    const { version, sourceRevision, generatedInputDigest } =
      operation.reservation;
    assert.equal(sourceRevision, env.GITHUB_SHA);
    const { manifestFile, catalogFile } = inputs.output;
    boundInputs(
      manifestFile,
      catalogFile,
      sourceRevision,
      version,
      generatedInputDigest,
    );
    mkdirSync(staging, { recursive: true });
    copyFileSync(manifestFile, join(staging, releaseInputsFile));
    copyFileSync(catalogFile, join(staging, releaseCatalogFile));
    writeFileSync(
      join(staging, "reservation.json"),
      JSON.stringify({
        version: stableWindowsVersion(version),
        source: sourceRevision,
        operationId,
        generatedInputDigest,
      }),
      { flag: "wx" },
    );
    break;
  }
  case "version": {
    const path = await download("windows-reservation");
    const {
      source,
      version,
      operationId: reserved,
      generatedInputDigest,
    } = JSON.parse(readFileSync(join(path, "reservation.json"), "utf8"));
    assert.equal(source, env.GITHUB_SHA);
    assert.equal(reserved, operationId);
    const inputs = boundInputs(
      join(path, releaseInputsFile),
      join(path, releaseCatalogFile),
      source,
      version,
      generatedInputDigest,
    );
    for (const [name, value] of Object.entries(inputs)) {
      assert(!/[\r\n]/u.test(value));
      appendFileSync(env.GITHUB_ENV, `${name}=${value}\n`);
    }
    appendFileSync(
      env.GITHUB_OUTPUT,
      `version=${stableWindowsVersion(version)}\n`,
    );
    break;
  }
  case "collect": {
    const [x64, arm64, receipt] = await Promise.all(
      ["windows-x64", "windows-arm64", "windows-qualification"].map(download),
    );
    for (const [name, path] of Object.entries({
      SITUATE_WINDOWS_X64: x64,
      SITUATE_WINDOWS_ARM64: arm64,
      SITUATE_WINDOWS_QUALIFICATION_FILE: join(receipt, "qualification.json"),
    }))
      appendFileSync(env.GITHUB_ENV, `${name}=${path}\n`);
    break;
  }
  default:
    throw new Error("Unknown Windows release stage.");
}
