import assert from "node:assert/strict";
import {
  existsSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { childEnvironment } from "./config.mjs";
import { main, stage } from "./deploy.mjs";

function temporary(t) {
  const path = realpathSync(mkdtempSync(join(tmpdir(), "situate-deploy-")));
  t.after(() => rmSync(path, { recursive: true, force: true }));
  return path;
}

test("subprocesses do not inherit unrelated credentials", () => {
  assert.deepEqual(
    childEnvironment({
      PATH: "/bin",
      HOME: "/tmp",
      HCLOUD_TOKEN: "synthetic",
      TEST_OPENAI_API_KEY: "synthetic",
      SSH_AUTH_SOCK: "/tmp/example",
    }),
    { PATH: "/bin", HOME: "/tmp" },
  );
});

test("staging contains localized static output but no source catalogs or private configuration", async (t) => {
  const directory = temporary(t);
  await stage(directory);
  const html = readFileSync(join(directory, "site/index.html"), "utf8");
  assert.ok(!html.includes("{{"));
  assert.match(html, /rel="canonical" href="https:\/\/getsituate\.com\/"/);
  for (const file of [
    ".env",
    "messages.en.json",
    "site.mjs",
    "media/birthday-fixture.json",
    "media/manifest.json",
  ])
    assert.equal(existsSync(join(directory, "site", file)), false, file);
  assert.ok(
    existsSync(join(directory, "site/media/provider-icons-license.txt")),
  );
  assert.ok(existsSync(join(directory, "site/design/brand/tokens.css")));
  assert.ok(existsSync(join(directory, "compose.yaml")));
});

test("website check rejects remote commands", async () => {
  await assert.rejects(main(["deploy"]), /Usage:/);
});
