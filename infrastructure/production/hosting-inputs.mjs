import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { fileURLToPath } from "node:url";

const repository = fileURLToPath(new URL("../../", import.meta.url));
export const revisionPattern = /^[a-f0-9]{40}$/;

const nginx = "infrastructure/production/docker/nginx.conf";
const excluded = /\/(?:[^/]+\.(?:test\.mjs|md|example)|test_[^/]+\.py)$/;

const application = [
  "infrastructure/production/blue-green/app",
  "infrastructure/backend/host/Caddyfile",
  "infrastructure/backend/host/sync.caddy",
  "services/backend/src",
  "services/backend/sync-protocol",
  "services/backend/Cargo.toml",
  "services/backend/Cargo.lock",
  "services/backend/.dockerignore",
  "services/backend/Dockerfile",
  "services/backend/LICENSE",
  "services/backend/image-notices.sh",
  "services/backend/docker-command.py",
  "package.json",
  "client/package.json",
  "client/package-lock.json",
  "client/admin",
  "client/scripts/ui-boundary.mjs",
  "client/scripts/ui-boundary.d.mts",
];

export function blueGreenDigest(revision, git = execFileSync, appOnly = false) {
  const paths = appOnly
    ? application
    : [
        ...application,
        nginx,
        "infrastructure/production/blue-green/state",
        "infrastructure/production/immutable/qualification-nginx.conf",
        "infrastructure/production/immutable/verify-state.py",
        "infrastructure/production/immutable/state.sh",
        "infrastructure/backend/host/runtime.py",
        "infrastructure/backend/preflight.py",
        "infrastructure/releases/remote.py",
        "infrastructure/production/immutable/website.py",
        "infrastructure/production/immutable/website_content.py",
      ];
  return digest(revision, git, paths);
}

export function hostingCommit(revision) {
  if (typeof revision !== "string" || !revisionPattern.test(revision))
    throw new Error("Expected a full hosting source commit.");
  return Buffer.from(revision, "hex").toString("hex") + "^{commit}";
}

function digest(revision, git, paths) {
  const commit = hostingCommit(revision);
  try {
    const tree = git(
      "/usr/bin/git",
      ["ls-tree", "-r", "--end-of-options", commit, "--", ...paths],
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
      .filter((entry) => !excluded.test(entry));
    if (!files.some((entry) => entry.endsWith("/blue-green/app/compose.yaml")))
      throw new Error("Missing application deployment inputs.");
    return createHash("sha256").update(files.join("\n")).digest("hex");
  } catch {
    throw new Error("Cannot read hosting inputs for this commit.");
  }
}
