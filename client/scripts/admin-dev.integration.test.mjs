import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { X509Certificate } from "node:crypto";
import { on, once } from "node:events";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { createServer } from "node:https";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import test from "node:test";
import { readTarget, startPortal } from "./admin-dev.mjs";

const token = "ab".repeat(32);
const credential = "cd".repeat(32);

test("the admin launcher accepts only the private loopback receipt", () => {
  const api = "https://127.0.0.1:41234";
  const mail = "http://127.0.0.1:41235";
  const ca = readFileSync(
    new URL(
      "../../tools/dev-tui/tests/fixtures/sync-first-ca.b64",
      import.meta.url,
    ),
    "utf8",
  ).trim();
  const receipt = `${api}\n${mail}\n${ca}\n${token}\n`;
  assert.equal(readTarget(receipt).api, api);
  for (const bad of [
    receipt.replace(api, "https://example.test"),
    receipt.replace(api, api + "@example.test"),
    receipt.replace(api, api + "/"),
    receipt.replace("https:", "http:"),
    receipt.replace(mail, "http://example.test"),
    receipt.replace("41235", "41234"),
    receipt.replace("41234", "65536"),
    receipt.replace(token, ""),
    receipt.replace(ca, "invalid"),
    receipt + "extra\n",
  ])
    assert.throws(() => readTarget(bad));
});

async function checkHotReload(url, file, path) {
  const client = await (await fetch(url + "/@vite/client")).text();
  const key = client.match(/const wsToken = "([^"]+)"/)?.[1];
  assert.ok(key);
  const socket = new WebSocket(
    `${url.replace("http:", "ws:")}/?token=${key}`,
    "vite-hmr",
  );
  const signal = AbortSignal.timeout(10000);
  try {
    await once(socket, "open", { signal });
    const style = await (await fetch(url + path + "?import")).text();
    assert.match(style, /--probe:before/);
    const messages = on(socket, "message", { signal });
    writeFileSync(file, ":root{--probe:after}");
    for await (const [{ data }] of messages) {
      const message = JSON.parse(data);
      if (
        message.type === "update" &&
        message.updates.some((update) => update.path === path)
      )
        break;
    }
    assert.match(
      await (await fetch(url + path + "?import")).text(),
      /--probe:after/,
    );
  } finally {
    socket.close();
  }
}

test("Vite forwards only same-origin portal calls over pinned TLS and isolates cookies", async (t) => {
  const dir = mkdtempSync(join(tmpdir(), "situate-admin-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const key = join(dir, "key.pem");
  const cert = execFileSync(
    "openssl",
    [
      "req",
      "-x509",
      "-newkey",
      "rsa:2048",
      "-nodes",
      "-keyout",
      key,
      "-days",
      "1",
      "-subj",
      "/CN=127.0.0.1",
      "-addext",
      "subjectAltName=IP:127.0.0.1",
      "-addext",
      "basicConstraints=critical,CA:TRUE",
    ],
    { stdio: ["ignore", "pipe", "ignore"], env: { PATH: process.env.PATH } },
  );
  const calls = [];
  const api = createServer({ cert, key: readFileSync(key) }, (req, res) => {
    calls.push(req.headers);
    req.resume();
    if (req.url === "/api/verify" || req.url === "/api/logout") {
      const login = req.url === "/api/verify";
      res.setHeader(
        "set-cookie",
        `__Host-situate-admin=${login ? credential : ""}; Max-Age=${login ? 1800 : 0}; Path=/; Secure; HttpOnly; SameSite=Strict`,
      );
    } else if (!req.headers.cookie) res.statusCode = 401;
    res.end("{}");
  });
  api.listen(0, "127.0.0.1");
  await once(api, "listening");
  t.after(() => api.close());
  const target = readTarget(
    `https://127.0.0.1:${api.address().port}\nhttp://127.0.0.1:1\n${new X509Certificate(cert).raw.toString("base64")}\n${token}\n`,
  );
  await assert.rejects(startPortal({ ...target, ca: [] }), /certificate/i);
  // Vite skips ignored directories such as test-results when watching for edits.
  const styles = mkdtempSync(
    fileURLToPath(new URL("../admin/hmr-", import.meta.url)),
  );
  t.after(() => rmSync(styles, { recursive: true, force: true }));
  const file = join(styles, "style.css");
  writeFileSync(file, ":root{--probe:before}");
  const portal = await startPortal(target);
  t.after(() => portal.close());
  const { url } = portal;
  const post = (path, headers) =>
    fetch(url + path, {
      method: "POST",
      body: "{}",
      headers: {
        origin: url,
        "content-type": "application/json",
        "x-situate-csrf": "1",
        ...headers,
      },
    });
  const page = await fetch(url);
  assert.match(await page.text(), /@vite\/client/);
  assert.equal(
    page.headers.get("content-security-policy"),
    "frame-ancestors 'none'",
  );
  assert.equal(
    (await post("/api/code", { origin: "http://example.test" })).status,
    403,
  );
  assert.equal(
    (await post("/api/code", { "x-situate-csrf": "0" })).status,
    403,
  );
  assert.equal((await post("/api/code?query")).status, 404);
  assert.equal((await post("/api/other")).status, 404);
  assert.equal(calls.length, 1);
  const first = await post("/api/session", {
    cookie: "other=private",
    authorization: "unrelated",
  });
  assert.equal(first.status, 401);
  assert.equal(first.headers.get("x-situate-environment"), "test");
  assert.equal(calls.at(-1).cookie, undefined);
  assert.equal(calls.at(-1).authorization, undefined);
  assert.equal(calls.at(-1)["x-situate-local-admin"], token);
  const set = (await post("/api/verify")).headers.get("set-cookie");
  assert.match(set, /Path=\/api\/; HttpOnly; SameSite=Strict; Max-Age=1800/);
  assert.ok(!set.includes(credential));
  const cookie = set.split(";")[0];
  await checkHotReload(url, file, `/${basename(styles)}/style.css`);
  assert.equal((await post("/api/accounts", { cookie })).status, 200);
  assert.equal(calls.at(-1).cookie, `__Host-situate-admin=${credential}`);
  assert.match(
    (await post("/api/logout", { cookie })).headers.get("set-cookie"),
    /Max-Age=0/,
  );
  assert.equal((await post("/api/session", { cookie })).status, 401);
});
