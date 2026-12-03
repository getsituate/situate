import assert from "node:assert/strict";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import {
  mkdirSync,
  mkdtempSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const cli = fileURLToPath(new URL("./review-screenshots.mjs", import.meta.url));
const desktop = "client/app/tests/visual/baselines/desktop";
const website = "website/visual/baselines/desktop";
const changed = `${desktop}/changed.png`;
const remoteOnly = `${desktop}/remote-only.png`;
const localOnly = `${desktop}/added\tlocally.png`;
const committed = `${website}/guides/committed.png`;
const staged = `${desktop}/staged.png`;
const png = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a0Z8AAAAASUVORK5CYII=",
  "base64",
);
const image = (label) => Buffer.concat([png, Buffer.from(label)]);
const git = (cwd, ...args) =>
  execFileSync("git", args, {
    cwd,
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"],
  }).trimEnd();
const write = (root, path, bytes) => {
  const file = join(root, path);
  mkdirSync(dirname(file), { recursive: true });
  writeFileSync(file, bytes);
};
const commitAll = (cwd, message) => {
  git(cwd, "add", "--all");
  git(
    cwd,
    "-c",
    "user.name=Review Test",
    "-c",
    "user.email=review@example.test",
    "-c",
    "commit.gpgsign=false",
    "commit",
    "-m",
    message,
  );
};

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), "screenshot review "));
  t.after(() => rmSync(root, { force: true, recursive: true }));
  const remote = join(root, "upstream");
  const clone = join(root, "clone");
  const worktree = join(root, "linked checkout");
  git(root, "init", "-b", "main", "upstream");
  write(remote, changed, image("fork"));
  write(remote, `${desktop}/unchanged.png`, png);
  write(remote, ".gitignore", "*.ignored.png\n");
  commitAll(remote, "Fork point");
  git(root, "clone", remote, clone);
  git(clone, "worktree", "add", "-b", "review", worktree);
  return { remote, worktree };
}

async function startReview(t, cwd) {
  const child = spawn(process.execPath, [cli, "--no-open"], { cwd });
  const closed = once(child, "close");
  t.after(async () => {
    child.kill();
    await closed;
  });
  let stderr = "";
  child.stderr.setEncoding("utf8").on("data", (text) => (stderr += text));
  return Promise.race([
    new Promise((resolve) => {
      let stdout = "";
      child.stdout.setEncoding("utf8").on("data", (text) => {
        stdout += text;
        const match = /Screenshot review: (http:\/\/127\.0\.0\.1:\d+\/)\n/.exec(
          stdout,
        );
        if (match) resolve(match[1]);
      });
    }),
    closed.then(([code]) => {
      throw new Error(`Review exited (${code}): ${stderr}`);
    }),
  ]);
}

test(
  "fetches the tip of origin/main and reviews worktree bytes without staging or overwriting them",
  { timeout: 15_000 },
  async (t) => {
    const { remote, worktree } = fixture(t);
    const fork = git(worktree, "rev-parse", "origin/main");
    write(remote, changed, image("main tip"));
    write(remote, remoteOnly, png);
    commitAll(remote, "Advance main");
    const tip = git(remote, "rev-parse", "HEAD");
    assert.notEqual(fork, tip);

    write(worktree, committed, png);
    write(worktree, changed, image("staged version"));
    commitAll(worktree, "Change screenshots on the branch");
    write(worktree, staged, png);
    git(worktree, "add", staged);
    write(worktree, changed, image("review this version"));
    write(worktree, localOnly, png);
    write(worktree, `${desktop}/preview.ignored.png`, png);
    write(worktree, "private.png", png);
    symlinkSync(
      join(worktree, "private.png"),
      join(worktree, desktop, "symlink.png"),
    );
    const before = git(worktree, "status", "--porcelain");

    const url = await startReview(t, join(worktree, desktop));
    const { commit, files } = await fetch(`${url}manifest.json`).then((reply) =>
      reply.json(),
    );
    assert.equal(commit, tip);
    assert.deepEqual(files, [
      { path: localOnly, before: false, after: true },
      { path: changed, before: true, after: true },
      { path: remoteOnly, before: true, after: false },
      { path: staged, before: false, after: true },
      { path: committed, before: false, after: true },
    ]);
    assert.equal(git(worktree, "rev-parse", "origin/main"), tip);
    assert.equal(git(worktree, "status", "--porcelain"), before);

    const get = (path) => fetch(new URL(path, url));
    const viewer = await get("");
    assert.match(viewer.headers.get("content-type"), /^text\/html/);
    assert.match(await viewer.text(), /<title>Screenshot review<\/title>/);
    const baseImage = await get("image/1/before");
    assert.equal(baseImage.headers.get("content-type"), "image/png");
    assert.deepEqual(
      Buffer.from(await baseImage.arrayBuffer()),
      image("main tip"),
    );
    assert.deepEqual(
      Buffer.from(await (await get("image/1/after")).arrayBuffer()),
      image("review this version"),
    );
    assert.equal((await get("image/2/after")).status, 404);
    assert.equal((await get("private.png")).status, 404);
    assert.equal((await get("image/99/after")).status, 404);
    assert.equal((await get("image/1/after?path=private.png")).status, 404);
    rmSync(join(worktree, changed));
    symlinkSync(join(worktree, "private.png"), join(worktree, changed));
    assert.equal((await get("image/1/after")).status, 409);
  },
);

test("a failed fetch does not open a review using a stale origin/main", (t) => {
  const { worktree } = fixture(t);
  const previous = git(worktree, "rev-parse", "origin/main");
  git(
    worktree,
    "remote",
    "set-url",
    "origin",
    join(worktree, "missing remote"),
  );
  const result = spawnSync(process.execPath, [cli, "--no-open"], {
    cwd: worktree,
    encoding: "utf8",
    timeout: 5000,
  });
  assert.equal(result.status, 1);
  assert.match(result.stderr, /Could not fetch origin\/main/);
  assert.doesNotMatch(result.stdout, /Screenshot review:/);
  assert.equal(git(worktree, "rev-parse", "origin/main"), previous);
});
