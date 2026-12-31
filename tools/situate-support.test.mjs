import assert from "node:assert/strict";
import { chmodSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { reports } from "./situate-support.mjs";

const id = "00000000-0000-4000-8000-000000000001";
const token = `sreport_${"a".repeat(64)}`;
const show = ["reports", "show", id];
const list = ["reports", "list"];

function fixture(t) {
  const dir = mkdtempSync(join(tmpdir(), "situate-support-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const file = join(dir, ".env");
  writeFileSync(
    file,
    `OTHER_SECRET=unrelated\nSITUATE_SUPPORT_TOKEN="${token}" # private\n`,
    { mode: 0o600 },
  );
  const send = t.mock.fn(() => Response.json({ items: [], next: null }));
  return { env: {}, file, send };
}

test("only the selected .env token reaches the fixed report endpoint", async (t) => {
  const options = fixture(t);
  const report = {
    id,
    description: "untrusted\n\x1b[2J",
    details: { events: [] },
  };
  options.send.mock.mockImplementation(() => Response.json(report));
  assert.deepEqual(await reports(show, options), report);
  const [url, init] = options.send.mock.calls[0].arguments;
  assert.equal(url, "https://admin.getsituate.com/api/report");
  assert.equal(init.method, "POST");
  assert.equal(init.redirect, "error");
  assert.equal(init.credentials, "omit");
  assert.equal(init.cache, "no-store");
  assert.deepEqual(JSON.parse(init.body), { id });
  assert.deepEqual(init.headers, {
    Authorization: `Bearer ${token}`,
    Origin: "https://admin.getsituate.com",
    "Content-Type": "application/json",
    "X-Situate-CSRF": "1",
  });
});

test("explicit environment wins even when empty; CI never falls back to .env", async (t) => {
  const options = fixture(t);
  for (const env of [
    { SITUATE_SUPPORT_TOKEN: "" },
    { CI: "true" },
    { SITUATE_SUPPORT_TOKEN: "wrong" },
  ]) {
    await assert.rejects(
      reports(list, { ...options, env }),
      /Set SITUATE_SUPPORT_TOKEN/,
    );
  }
  assert.equal(options.send.mock.callCount(), 0);
  const override = `sreport_${"b".repeat(64)}`;
  chmodSync(options.file, 0o644);
  await reports(list, {
    ...options,
    env: { CI: "true", SITUATE_SUPPORT_TOKEN: override },
  });
  assert.equal(
    options.send.mock.calls[0].arguments[1].headers.Authorization,
    `Bearer ${override}`,
  );
});

test("missing, malformed and non-private files fail before network access", async (t) => {
  const options = fixture(t);
  if (process.getuid) {
    chmodSync(options.file, 0o644);
    await assert.rejects(reports(list, options), /0600/);
    chmodSync(options.file, 0o600);
  }
  writeFileSync(options.file, "SITUATE_SUPPORT_TOKEN=invalid\n");
  await assert.rejects(reports(list, options), /Set SITUATE_SUPPORT_TOKEN/);
  rmSync(options.file);
  await assert.rejects(reports(list, options), /Set SITUATE_SUPPORT_TOKEN/);
  assert.equal(options.send.mock.callCount(), 0);
});

test("empty filtered pages keep their cursor until the time boundary", async (t) => {
  const options = fixture(t);
  const day = 86400000;
  t.mock.method(Date, "now", () => 10 * day);
  const item = { id, receivedAt: 3 * day, platform: "macos" };
  const next = "a".repeat(32);
  const args = [...list, "--platform", "macos", "--since", "7d"];
  options.send.mock.mockImplementationOnce(() =>
    Response.json({ items: [{ ...item, platform: "ios" }], next }),
  );
  assert.deepEqual(await reports(args, options), { items: [], next });
  options.send.mock.mockImplementationOnce(() =>
    Response.json({
      items: [item, { ...item, receivedAt: 3 * day - 1 }],
      next,
    }),
  );
  assert.deepEqual(await reports([...args, `--after=${next}`], options), {
    items: [item],
    next: null,
  });
  const [url, init] = options.send.mock.calls[1].arguments;
  assert.equal(url, "https://admin.getsituate.com/api/reports");
  assert.deepEqual(JSON.parse(init.body), { after: next });
});

test("rejects unexpected commands and input without contacting the server", async (t) => {
  const options = fixture(t);
  for (const args of [
    ["login"],
    ["reports", "show", "invalid"],
    [...list, "--since", "31d"],
    [...list, "--after=bad"],
    [...list, "--token", token],
  ]) {
    await assert.rejects(
      reports(args, options),
      (error) =>
        error.message.startsWith("Usage:") && !error.message.includes(token),
    );
  }
  assert.equal(options.send.mock.callCount(), 0);
});

test("rejects mismatched details and does not retry or print HTTP error bodies", async (t) => {
  const options = fixture(t);
  options.send.mock.mockImplementationOnce(() =>
    Response.json({ id: "other", details: {} }),
  );
  await assert.rejects(reports(show, options), /Invalid report response/);
  for (const status of [301, 401, 404, 429, 500]) {
    options.send.mock.mockImplementationOnce(
      () => new Response("private error", { status }),
    );
    await assert.rejects(reports(show, options), {
      message: `Support API: HTTP ${status}.`,
    });
  }
  assert.equal(options.send.mock.callCount(), 6);
});
