import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { setTimeout } from "node:timers/promises";
import test from "node:test";
import { childEnvironment } from "../website/config.mjs";
import { stage } from "./deploy.mjs";

function docker(args) {
  const result = spawnSync("docker", args, {
    encoding: "utf8",
    env: childEnvironment(),
  });
  assert.equal(result.status, 0, result.stderr);
  return result.stdout.trim();
}

test(
  "production hosting isolates metadata, immutable downloads and private publisher data",
  { timeout: 120000 },
  async (t) => {
    const directory = mkdtempSync(
      join(tmpdir(), "situate-production-hosting-"),
    );
    t.after(() => rmSync(directory, { recursive: true, force: true }));
    await stage(directory);
    const data = join(directory, "distribution");
    const metadata = join(data, "releases/1.2.3/metadata");
    const windows = "releases/1.2.2";
    const jobs = join(
      data,
      "public-pages/jobs/studentische-aushilfe-social-media-community",
    );
    mkdirSync(metadata, { recursive: true, mode: 0o755 });
    mkdirSync(join(data, windows, "metadata"), {
      recursive: true,
      mode: 0o755,
    });
    const windowsExecutables = {
      "Situate-1.2.2-windows-x64-setup.exe": "x64 installer",
      "Situate-1.2.2-windows-arm64-setup.exe": "ARM64 installer",
    };
    for (const [file, contents] of Object.entries({
      ...windowsExecutables,
      "Situate-1.2.3-windows-x64-setup.exe": "wrong version",
      "Situate-1.2.2-windows-x86-setup.exe": "wrong architecture",
      "unknown.exe": "unrelated executable",
    }))
      writeFileSync(join(data, windows, file), contents, { mode: 0o644 });
    for (const file of ["windows-update.json", "windows-download.json"])
      writeFileSync(
        join(data, windows, "metadata", file),
        '{"version":"1.2.2"}',
        { mode: 0o644 },
      );
    symlinkSync(`${windows}/metadata`, join(data, "current-windows-release"));
    mkdirSync(jobs, { recursive: true, mode: 0o755 });
    writeFileSync(join(jobs, "index.html"), "<p>Open role</p>", {
      mode: 0o644,
    });
    writeFileSync(join(data, "public-pages/style.css"), "body {}", {
      mode: 0o644,
    });
    writeFileSync(join(directory, "site/guides/feed.xml"), "<feed/>", {
      mode: 0o644,
    });
    writeFileSync(
      join(metadata, "update.json"),
      '{"version":"1.2.3","distribution":"direct"}',
      { mode: 0o644 },
    );
    writeFileSync(join(metadata, "download.json"), '{"version":"1.2.3"}', {
      mode: 0o644,
    });
    writeFileSync(
      join(metadata, "descriptor.json"),
      '{"internal":"not-public"}',
      { mode: 0o644 },
    );
    writeFileSync(
      join(data, "releases/1.2.3/Situate-1.2.3.dmg"),
      "Situate fixture",
      { mode: 0o644 },
    );
    mkdirSync(join(data, "releases/2.0.0-beta.1+build-01"), { mode: 0o755 });
    writeFileSync(
      join(
        data,
        "releases/2.0.0-beta.1+build-01/Situate-2.0.0-beta.1+build-01.dmg",
      ),
      "beta fixture",
      { mode: 0o644 },
    );
    writeFileSync(join(data, "publish.pending"), "synthetic-private-journal", {
      mode: 0o600,
    });
    symlinkSync("releases/1.2.3/metadata", join(data, "current-release"));
    const image = readFileSync(join(directory, "compose.yaml"), "utf8").match(
      /image: (nginx@sha256:[a-f0-9]{64})$/m,
    )[1];
    // Keep browser events inside the test container, including on machines with network access.
    const config = join(directory, "nginx.conf");
    const nginx = readFileSync(config, "utf8");
    assert.ok(nginx.includes("proxy_pass https://$ingest_host/e/?ip=0;"));
    writeFileSync(
      config,
      nginx
        .replace("eu.i.posthog.com", "127.0.0.1:8082")
        .replace("https://$ingest_host/", "http://$ingest_host/")
        .replace(
          "http {",
          `http {
    server {
        listen 127.0.0.1:8082;
        location = /e/ {
            add_header Set-Cookie "unexpected=1";
            return 200 "$request_method|$args|$content_type|$content_length|$http_cookie|$http_authorization|$http_x_forwarded_for|$http_referer|$http_user_agent";
        }
    }`,
        ),
    );
    const name = `situate-production-test-${randomBytes(8).toString("hex")}`;
    docker([
      "create",
      "--name",
      name,
      "--user",
      "101:101",
      "--read-only",
      "--cap-drop",
      "ALL",
      "--security-opt",
      "no-new-privileges:true",
      "--publish",
      "127.0.0.1::8080",
      "--tmpfs",
      "/tmp:uid=101,gid=101,mode=0700",
      "--tmpfs",
      "/var/cache/nginx:uid=101,gid=101,mode=0700",
      "--volume",
      `${directory}/nginx.conf:/etc/nginx/nginx.conf:ro`,
      "--volume",
      `${directory}/site:/usr/share/nginx/html:ro`,
      "--volume",
      `${data}:/srv/distribution:ro`,
      image,
    ]);
    t.after(() => docker(["rm", "--force", name]));
    docker(["start", name]);
    const origin = `http://${docker(["port", name, "8080/tcp"])}`;
    let ready;
    for (let attempt = 0; attempt < 50; attempt++) {
      try {
        ready = await fetch(`${origin}/healthz`, {
          signal: AbortSignal.timeout(1000),
        });
        if (ready.ok) break;
      } catch {
        /* The container may still be starting. */
      }
      await setTimeout(100);
    }
    assert.equal(ready?.status, 200, docker(["logs", name]));
    const page = await fetch(origin);
    assert.equal(page.status, 200);
    assert.match(
      page.headers.get("content-security-policy"),
      /connect-src 'self'/,
    );
    assert.equal(page.headers.get("x-robots-tag"), null);
    const endpoint = `${origin}/bend/e/`;
    assert.equal((await fetch(endpoint)).status, 405);
    const post = {
      method: "POST",
      body: "{}",
      headers: {
        origin: "https://getsituate.com",
        "content-type": "application/json",
        cookie: "session=private",
        authorization: "Bearer synthetic",
        "x-forwarded-for": "192.0.2.1",
        referer: "https://getsituate.com/private",
      },
    };
    const event = await fetch(`${endpoint}?ip=1&extra=test`, post);
    assert.equal(event.status, 200);
    assert.equal(event.headers.get("set-cookie"), null);
    assert.equal(await event.text(), "POST|ip=0|application/json|2|||||");
    assert.equal((await fetch(endpoint, { ...post, headers: {} })).status, 403);
    assert.equal((await fetch(`${origin}/bend/flags/`, post)).status, 404);
    const previous = await fetch(`${origin}/ingest/e/`, post);
    assert.equal(previous.status, 200);
    assert.equal(await previous.text(), "POST|ip=0|application/json|2|||||");
    const robots = await fetch(`${origin}/robots.txt`);
    assert.equal(robots.status, 200);
    assert.match(robots.headers.get("content-type"), /^text\/plain/);
    assert.equal(
      await robots.text(),
      "User-agent: *\nDisallow:\nSitemap: https://getsituate.com/sitemap.xml\n",
    );
    for (const [path, destination] of [
      ["/guides", "/guides/"],
      ["/guides?test=1", "/guides/?test=1"],
      ["/product.html", "/"],
      ["/system", "/"],
      ["/system/", "/"],
      ["/system/index.html", "/"],
    ]) {
      const response = await fetch(origin + path, { redirect: "manual" });
      assert.ok([301, 308].includes(response.status), path);
      assert.equal(response.headers.get("location"), destination, path);
      const target = await fetch(origin + destination, { redirect: "error" });
      assert.equal(target.status, 200, path);
    }
    const previousPage = join(directory, "site/product.html");
    writeFileSync(previousPage, "<h1>Previous site</h1>", { mode: 0o644 });
    try {
      const previous = await fetch(origin + "/product.html", {
        redirect: "error",
      });
      assert.equal(await previous.text(), "<h1>Previous site</h1>");
    } finally {
      rmSync(previousPage);
    }
    assert.equal((await fetch(`${origin}/missing.html`)).status, 404);
    assert.equal((await fetch(`${origin}/download.js`)).status, 200);
    for (const [route, file, type] of [
      ["guides/", "guides/index.html", "text/html"],
      [
        "guides/create-a-workspace.html",
        "guides/create-a-workspace.html",
        "text/html",
      ],
      [
        "guides/assets/workspace-create.webp",
        "guides/assets/workspace-create.webp",
        "image/webp",
      ],
      [
        "examples/engineering-radar.zip",
        "examples/engineering-radar.zip",
        "application/zip",
      ],
      ["guides/feed.xml", "guides/feed.xml", "text/xml"],
      ["guides/sitemap.xml", "guides/sitemap.xml", "application/xml"],
      ["sitemap.xml", "sitemap.xml", "application/xml"],
    ]) {
      const response = await fetch(`${origin}/${route}`, { redirect: "error" });
      assert.equal(response.status, 200, route);
      assert.equal(response.headers.get("content-type"), type, route);
      assert.equal(response.headers.get("x-robots-tag"), null, route);
      assert.deepEqual(
        Buffer.from(await response.arrayBuffer()),
        readFileSync(join(directory, "site", file)),
        route,
      );
    }
    for (const path of ["update.json", "download.json"]) {
      const response = await fetch(`${origin}/releases/current/${path}`);
      assert.equal(response.status, 200);
      assert.equal(
        response.headers.get("cache-control"),
        "no-store, max-age=0",
      );
      assert.match(response.headers.get("content-type"), /application\/json/);
      assert.equal(response.headers.get("x-content-type-options"), "nosniff");
      assert.equal((await response.json()).version, "1.2.3");
    }
    for (const file of ["update.json", "download.json"]) {
      const response = await fetch(
        `${origin}/releases/windows/current/${file}`,
      );
      assert.equal(response.status, 200);
      assert.equal(
        response.headers.get("cache-control"),
        "no-store, max-age=0",
      );
      assert.match(response.headers.get("content-type"), /application\/json/);
      assert.equal((await response.json()).version, "1.2.2");
    }
    for (const [file, contents] of Object.entries(windowsExecutables)) {
      const url = `${origin}/${windows}/${file}`;
      const response = await fetch(url);
      assert.equal(response.status, 200);
      assert.equal(
        response.headers.get("content-type"),
        "application/octet-stream",
      );
      assert.equal(response.headers.get("content-disposition"), "attachment");
      assert.equal(
        response.headers.get("cache-control"),
        "public, max-age=31536000, immutable",
      );
      assert.equal(await response.text(), contents);
      const chunk = await fetch(url, { headers: { Range: "bytes=1-3" } });
      assert.equal(chunk.status, 206);
      assert.equal(await chunk.text(), contents.slice(1, 4));
    }
    const missingWindows = await fetch(
      `${origin}/releases/1.2.3/Situate-1.2.3-windows-x64-setup.exe`,
    );
    assert.equal(missingWindows.status, 404);
    assert.equal(missingWindows.headers.get("cache-control"), "no-store");
    const artifact = `${origin}/releases/1.2.3/Situate-1.2.3.dmg`;
    const head = await fetch(artifact, { method: "HEAD" });
    assert.equal(head.status, 200);
    assert.equal(head.headers.get("content-length"), "15");
    assert.equal(await head.text(), "");
    assert.equal(
      head.headers.get("cache-control"),
      "public, max-age=31536000, immutable",
    );
    const range = await fetch(artifact, { headers: { Range: "bytes=1-3" } });
    assert.equal(range.status, 206);
    assert.equal(range.headers.get("content-range"), "bytes 1-3/15");
    assert.equal(await range.text(), "itu");
    const prerelease = await fetch(
      `${origin}/releases/2.0.0-beta.1+build-01/Situate-2.0.0-beta.1+build-01.dmg`,
    );
    assert.equal(prerelease.status, 200);
    assert.equal(await prerelease.text(), "beta fixture");
    for (const path of [
      "/.env",
      "/.git/config",
      "/site.mjs",
      "/messages.en.json",
      "/publish.pending",
      "/releases/",
      "/releases/1.2.3/",
      "/releases/1.2.3/metadata/download.json",
      "/releases/current/descriptor.json",
      "/releases/current/",
      "/current-release/update.json",
      "/releases/1.2.3/missing.dmg",
      `/${windows}/unknown.exe`,
      `/${windows}/Situate-1.2.2-windows-x86-setup.exe`,
      `/${windows}/Situate-1.2.3-windows-x64-setup.exe`,
      `/${windows}/metadata/windows-download.json`,
      "/public-pages/analytics.js",
      "/public-pages/style.css",
      "/public-pages/jobs/studentische-aushilfe-social-media-community/",
      "/jobs/studentische-aushilfe-social-media-community/",
      "/jobs/smc",
      ...["rhk", "thk", "uzk"].flatMap((school) =>
        ["community", "ai"].map((campaign) => `/go/${school}-${campaign}`),
      ),
    ])
      assert.equal((await fetch(origin + path)).status, 404, path);
    const missing = await fetch(
      `${origin}/releases/9.9.9/not-yet-published.dmg`,
    );
    assert.equal(missing.status, 404);
    assert.equal(missing.headers.get("cache-control"), "no-store");
  },
);
