import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

function requireMatch(ok) {
  if (!ok) throw new Error("Unverified operator rotation.");
}

export function target(env, main, now) {
  const grant = JSON.parse(env.HOSTING_ROTATION);
  const key = /^ssh-ed25519 [A-Za-z0-9+/]{68}$/;
  requireMatch(
    env.GITHUB_REPOSITORY === "getsituate/situate" &&
      env.GITHUB_EVENT_NAME === "workflow_dispatch" &&
      env.GITHUB_REF === "refs/heads/main" &&
      env.GITHUB_REF_PROTECTED === "true" &&
      env.GITHUB_RUN_ATTEMPT === "1" &&
      grant.actor === env.GITHUB_ACTOR_ID &&
      /^[1-9][0-9]+$/.test(grant.actor) &&
      /^[a-f0-9]{40}$/.test(main) &&
      grant.revision === main &&
      env.GITHUB_SHA === main &&
      Number.isSafeInteger(grant.expires) &&
      grant.expires > now &&
      grant.expires <= now + 3600000 &&
      typeof grant.server === "string" &&
      /^[1-9][0-9]{0,14}$/.test(grant.server) &&
      [grant.ca, grant.next].every(
        (value) => typeof value === "string" && key.test(value),
      ) &&
      grant.ca !== grant.next,
  );
  return grant;
}

// The serving account owns this file. Never replace or truncate a working login.
export const authorize = String.raw`
import fcntl, json, os, stat, sys
from pathlib import Path

def check(ok):
    if not ok:
        raise SystemExit(1)

current, successor = json.load(sys.stdin)
verify = current == successor
path = Path(".ssh/authorized_keys")
check(not path.parent.is_symlink() and path.parent.is_dir())
mode = os.O_RDONLY if verify else os.O_RDWR | os.O_APPEND
with os.fdopen(os.open(path, mode | os.O_NOFOLLOW), "r" if verify else "r+") as f:
    fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
    info = os.fstat(f.fileno())
    check(stat.S_ISREG(info.st_mode) and info.st_uid == os.getuid())
    check(info.st_nlink == 1 and not info.st_mode & 0o022)
    data = f.read()
    entries = data.splitlines()
    if verify:
        check(len(entries) == 2 and entries[1] == successor and entries[0] != successor)
    else:
        check(entries == [current])
        f.write(("" if data.endswith("\n") else "\n") + successor + "\n")
        f.flush()
        os.fsync(f.fileno())
`;

function run(file, args, input) {
  return execFileSync(file, args, {
    input,
    env: { PATH: "/usr/bin:/bin", HOME: process.env.HOME },
    encoding: "utf8",
    stdio: ["pipe", "pipe", "pipe"],
    timeout: 20000,
  }).trim();
}

function rotate(root, env) {
  const main = run("/usr/bin/git", [
    "ls-remote",
    "https://github.com/getsituate/situate.git",
    "refs/heads/main",
  ]).split(/\s+/)[0];
  const grant = target(env, main, Date.now());
  requireMatch(run("/usr/bin/git", ["rev-parse", "HEAD"]) === main);
  const identity = join(root, "operator");
  const hosts = join(root, "hosts");
  const options = { mode: 0o600, flag: "wx" };
  writeFileSync(identity, env.HOSTING_OPERATOR_KEY.trim() + "\n", options);
  writeFileSync(
    hosts,
    "@cert-authority getsituate.com " + grant.ca + "\n",
    options,
  );
  const current = run("/usr/bin/ssh-keygen", ["-y", "-P", "", "-f", identity])
    .split(/\s+/)
    .slice(0, 2)
    .join(" ");
  requireMatch(
    /^ssh-ed25519 [A-Za-z0-9+/]{68}$/.test(current) && current !== grant.ca,
  );
  const verify = current === grant.next;
  const output = run(
    "/usr/bin/ssh",
    [
      "-T",
      "-F",
      "/dev/null",
      "-o",
      "BatchMode=yes",
      "-o",
      "IdentitiesOnly=yes",
      "-o",
      "ConnectTimeout=10",
      "-o",
      "StrictHostKeyChecking=yes",
      "-o",
      "HostKeyAlgorithms=ssh-ed25519-cert-v01@openssh.com",
      "-o",
      "GlobalKnownHostsFile=/dev/null",
      "-o",
      "UserKnownHostsFile=" + hosts,
      "-i",
      identity,
      "situate-ops@getsituate.com",
      `test "$(/usr/bin/python3 -I /usr/local/lib/situate/host-enrollment.py --instance-id)" = "${grant.server}" && sudo -n true && /usr/bin/python3 -I -c '${authorize}' && echo confirmed`,
    ],
    JSON.stringify([current, grant.next]),
  );
  requireMatch(output === "confirmed");
  console.log(
    verify
      ? "Successor login verified."
      : "Successor added alongside the existing operator.",
  );
}

if (import.meta.main) {
  const root = mkdtempSync(join(tmpdir(), "hosting-operator-"));
  try {
    rotate(root, process.env);
  } catch {
    console.error(
      "Could not confirm operator access. Inspect both logins before continuing.",
    );
    process.exitCode = 1;
  } finally {
    rmSync(root, { force: true, recursive: true });
  }
}
