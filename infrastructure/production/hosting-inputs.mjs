import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { fileURLToPath } from "node:url";

const repository = fileURLToPath(new URL("../../", import.meta.url));
export const revisionPattern = /^[a-f0-9]{40}$/;

// The image and bootstrap inputs require a new host; runner-only changes do not.
const inputs = [
  "infrastructure/production/docker/nginx.conf",
  "infrastructure/production/immutable",
  "infrastructure/releases/remote.py",
  "infrastructure/backend/host",
  "infrastructure/backend/backend-host.py",
  "infrastructure/backend/preflight.py",
  "infrastructure/backend/backup.py",
  "infrastructure/backend/situate-backup.timer",
  "infrastructure/backend/situate-backup.service",
  "infrastructure/backend/situate-backup-alert.service",
  "services/backend/src/catalog.sql",
];
const runnerOnly =
  /\/(?:[^/]+\.(?:test\.mjs|md|example)|test_[^/]+\.py|(?:continuous-deploy|enrollment|hosting-inventory|probe)\.mjs|(?:api_rollout|github-rehearsal|rehearsal_fixture)\.py)$/;

export function hostingDigest(revision, git = execFileSync) {
  if (!revisionPattern.test(revision ?? ""))
    throw new Error("Expected a full hosting source commit.");
  try {
    const tree = git(
      "/usr/bin/git",
      [
        "ls-tree",
        "-r",
        "--end-of-options",
        Buffer.from(revision, "hex").toString("hex") + "^{commit}",
        "--",
        ...inputs,
      ],
      {
        cwd: repository,
        encoding: "utf8",
        stdio: ["ignore", "pipe", "pipe"],
        timeout: 15_000,
      },
    );
    const files = tree
      .trimEnd()
      .split("\n")
      .filter((entry) => !runnerOnly.test(entry));
    if (!files.some((entry) => entry.endsWith("/immutable/bake.sh")))
      throw new Error("Missing immutable hosting inputs.");
    return createHash("sha256").update(files.join("\n")).digest("hex");
  } catch {
    throw new Error("Cannot read immutable hosting inputs for this commit.");
  }
}
