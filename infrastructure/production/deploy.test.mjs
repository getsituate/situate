import assert from "node:assert/strict";
import {
  lstatSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  existsSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { landingContentSecurityPolicy } from "../../website/site.mjs";
import { main, stage } from "./deploy.mjs";

function temporary(t) {
  const directory = mkdtempSync(join(tmpdir(), "situate-production-stage-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  return directory;
}
test("production stage contains public website/download assets and repository-owned service configuration", async (t) => {
  const directory = temporary(t);
  await stage(directory);
  for (const name of [
    "compose.yaml",
    "nginx.conf",
    "site/index.html",
    "site/download.js",
  ])
    assert.equal(existsSync(join(directory, name)), true, name);
  for (const name of [
    "site/.env",
    "site/.git/config",
    "site/messages.en.json",
    "site/site.mjs",
    "site/media/birthday-fixture.json",
  ])
    assert.equal(existsSync(join(directory, name)), false, name);
  const nginx = readFileSync(join(directory, "nginx.conf"), "utf8");
  assert.ok(nginx.includes(landingContentSecurityPolicy));
  assert.doesNotMatch(nginx, /download-counter/i);
  assert.equal(nginx.match(/\bproxy_pass\b/g)?.length, 1);
  assert.ok(nginx.includes("set $ingest_host eu.i.posthog.com;"));
  assert.ok(nginx.includes("proxy_pass https://$ingest_host/e/?ip=0;"));
  assert.ok(nginx.includes("proxy_ssl_verify on;"));
  assert.match(nginx, /current-release\/download\.json/);
  if (process.platform !== "win32") {
    assert.equal(lstatSync(join(directory, "site")).mode & 0o777, 0o755);
    assert.equal(
      lstatSync(join(directory, "site/index.html")).mode & 0o777,
      0o644,
    );
  }
});

test("local production check only builds and validates Compose without host configuration", async () => {
  const calls = [];
  await main(["check"], {
    execute: (...args) => calls.push(args),
  });
  assert.equal(calls.length, 1);
  const [[command, args]] = calls;
  assert.equal(command, "docker");
  assert.match(args[2], /blue-green\/state\/compose\.yaml$/);
  assert.deepEqual(args.slice(-2), ["config", "--quiet"]);
});

test("production check rejects remote commands", async () => {
  await assert.rejects(main(["deploy"]), /Usage:/);
});
