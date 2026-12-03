#!/usr/bin/env node
import { execFile } from "node:child_process";
import { createHash } from "node:crypto";
import { constants } from "node:fs";
import { open, readFile, realpath } from "node:fs/promises";
import { createServer } from "node:http";
import { join } from "node:path";
import { promisify } from "node:util";

const run = promisify(execFile);
const directories = [
  "client/app/tests/visual/baselines",
  "website/visual/baselines",
];
const mainRef = "refs/remotes/origin/main";
const pngSignature = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);
const assets = new Map([
  ["/", ["index.html", "text/html; charset=utf-8"]],
  ["/review.css", ["review.css", "text/css; charset=utf-8"]],
  ["/review.mjs", ["review.mjs", "text/javascript; charset=utf-8"]],
]);

async function git(root, args, options) {
  const { stdout } = await run("git", args, {
    cwd: root,
    maxBuffer: 32 * 1024 * 1024,
    ...options,
  });
  return stdout;
}

function blobId(bytes, hash) {
  return createHash(hash)
    .update(`blob ${bytes.length}\0`)
    .update(bytes)
    .digest("hex");
}

async function worktreeImage(root, path) {
  const file = join(root, path);
  try {
    if ((await realpath(file)) !== file) return null;
    await using handle = await open(
      file,
      constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK,
    );
    return (await handle.stat()).isFile() ? await handle.readFile() : null;
  } catch (error) {
    if (["ENOENT", "ENOTDIR", "ELOOP"].includes(error.code)) return null;
    throw error;
  }
}

async function compare(root) {
  try {
    await git(
      root,
      [
        "fetch",
        "--no-tags",
        "--no-prune",
        "--no-recurse-submodules",
        "--no-write-fetch-head",
        "--no-auto-maintenance",
        "origin",
        `+refs/heads/main:${mainRef}`,
      ],
      { env: { ...process.env, GIT_TERMINAL_PROMPT: "0" } },
    );
  } catch {
    throw new Error(
      "Could not fetch origin/main. Check your connection and Git access, then try again.",
    );
  }
  const commit = (await git(root, ["rev-parse", "--verify", mainRef])).trim();
  const hash = commit.length === 40 ? "sha1" : "sha256";
  const [baseTree, worktreePaths] = await Promise.all([
    git(root, ["ls-tree", "-r", "-z", commit, "--", ...directories]),
    git(root, [
      "ls-files",
      "-z",
      "--cached",
      "--others",
      "--exclude-standard",
      "--",
      ...directories,
    ]),
  ]);
  const baseImages = new Map();
  for (const entry of baseTree.split("\0")) {
    const tab = entry.indexOf("\t");
    const [mode, , oid] = entry.slice(0, tab).split(" ");
    if (mode === "100644" || mode === "100755")
      baseImages.set(entry.slice(tab + 1), oid);
  }
  const paths = [
    ...new Set([...baseImages.keys(), ...worktreePaths.split("\0")]),
  ]
    .filter(
      (path) =>
        path.endsWith(".png") &&
        directories.some((dir) => path.startsWith(`${dir}/`)),
    )
    .sort((a, b) => (a < b ? -1 : a > b ? 1 : 0));
  const files = [];
  for (let start = 0; start < paths.length; start += 16) {
    const batch = await Promise.all(
      paths.slice(start, start + 16).map(async (path) => {
        const before = baseImages.get(path) ?? null;
        const bytes = await worktreeImage(root, path);
        const after = bytes ? blobId(bytes, hash) : null;
        return before === after ? null : { path, before, after };
      }),
    );
    files.push(...batch.filter(Boolean));
  }
  return { commit, files, hash };
}

function serve(root, { commit, files, hash }) {
  const manifest = JSON.stringify({
    commit,
    files: files.map(({ path, before, after }) => ({
      path,
      before: !!before,
      after: !!after,
    })),
  });
  const server = createServer(async (request, response) => {
    response.setHeader("Cache-Control", "no-store");
    response.setHeader("X-Content-Type-Options", "nosniff");
    response.setHeader("Cross-Origin-Resource-Policy", "same-origin");
    response.setHeader(
      "Content-Security-Policy",
      "default-src 'self'; base-uri 'none'; frame-ancestors 'none'",
    );
    const send = (status, type, body) =>
      response.writeHead(status, { "Content-Type": type }).end(body);
    if (request.headers.host !== `127.0.0.1:${server.address().port}`)
      return send(403, "text/plain", "Forbidden");
    if (request.method !== "GET")
      return send(405, "text/plain", "Method not allowed");

    try {
      const asset = assets.get(request.url);
      if (asset) {
        const [file, type] = asset;
        return send(
          200,
          type,
          await readFile(
            new URL(`./screenshot-review/${file}`, import.meta.url),
          ),
        );
      }
      if (request.url === "/manifest.json")
        return send(200, "application/json", manifest);

      const match = /^\/image\/(0|[1-9]\d*)\/(before|after)$/.exec(request.url);
      const file = match && files[Number(match[1])];
      const oid = file?.[match[2]];
      if (!oid) return send(404, "text/plain", "Not found");
      const bytes =
        match[2] === "before"
          ? await git(root, ["cat-file", "blob", oid], { encoding: "buffer" })
          : await worktreeImage(root, file.path);
      if (!bytes || (match[2] === "after" && blobId(bytes, hash) !== oid)) {
        return send(
          409,
          "text/plain",
          "Screenshot changed. Reopen the review.",
        );
      }
      if (!bytes.subarray(0, pngSignature.length).equals(pngSignature)) {
        return send(415, "text/plain", "Not a PNG");
      }
      return send(200, "image/png", bytes);
    } catch {
      return send(500, "text/plain", "Could not read the file");
    }
  });
  return server.listen(0, "127.0.0.1");
}

async function main(args) {
  if (args.length === 1 && args[0] === "--help") {
    console.log(
      "Usage: node tools/review-screenshots.mjs [--no-open]\n\nFetch origin/main and compare its screenshot baselines with the current worktree.",
    );
    return;
  }
  if (args.length && (args.length !== 1 || args[0] !== "--no-open"))
    throw new Error("Unknown option. See --help.");
  const root = await realpath(
    (await git(process.cwd(), ["rev-parse", "--show-toplevel"])).replace(
      /\n$/,
      "",
    ),
  );
  console.log("Fetching origin/main…");
  const comparison = await compare(root);
  const server = serve(root, comparison);
  server.once("error", (error) => {
    console.error(`Could not serve the screenshot review: ${error.message}`);
    process.exitCode = 1;
  });
  server.once("listening", async () => {
    const url = `http://127.0.0.1:${server.address().port}/`;
    console.log(`Screenshot review: ${url}`);
    if (!args.length) {
      try {
        await run(process.platform === "darwin" ? "open" : "xdg-open", [url]);
      } catch {
        console.error(`Could not open the browser. Open ${url} manually.`);
      }
    }
  });
}

try {
  await main(process.argv.slice(2));
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
