import assert from "node:assert/strict";
import { createHash, X509Certificate } from "node:crypto";
import { createInterface } from "node:readline";
import {
  chromium,
  expect,
} from "../../client/node_modules/@playwright/test/index.mjs";

const origin = "https://admin.getsituate.com";
const input = createInterface({ input: process.stdin });
const lines = input[Symbol.asyncIterator]();
let stage = "launch";
let browser;

async function run() {
  const { port, certificate, admin, owner } = JSON.parse(
    (await lines.next()).value,
  );
  assert(Number.isInteger(port) && port > 0 && port <= 65535);
  const leaf = new X509Certificate(Buffer.from(certificate, "base64"));
  const pin = createHash("sha256")
    .update(leaf.publicKey.export({ type: "spki", format: "der" }))
    .digest("base64");
  browser = await chromium.launch({
    args: [
      "--no-proxy-server",
      "--disable-quic",
      `--host-resolver-rules=MAP admin.getsituate.com:443 127.0.0.1:${port}, MAP * ~NOTFOUND`,
      `--ignore-certificate-errors-spki-list=${pin}`,
    ],
  });
  const context = await browser.newContext({
    locale: "en-US",
    serviceWorkers: "block",
    acceptDownloads: false,
  });
  let violation = false;
  await context.routeWebSocket("**/*", (socket) => {
    violation = true;
    return socket.close();
  });
  await context.route("**/*", (route) => {
    const request = route.request();
    const url = new URL(request.url());
    const allowed =
      (request.method() === "GET" &&
        /^\/(?:assets\/[\w.-]+)?$/.test(url.pathname)) ||
      (request.method() === "POST" &&
        /^\/api\/(code|verify|session|reports|report|accounts|account|logout)$/.test(
          url.pathname,
        ));
    if (url.href !== origin + url.pathname || !allowed) {
      violation = true;
      return route.abort();
    }
    return route.continue();
  });
  const page = await context.newPage();
  page.setDefaultTimeout(10000);
  const sensitive = [admin, owner, "sreport_"];
  page.on("console", (message) => {
    if (sensitive.some((value) => message.text().includes(value)))
      violation = true;
  });
  page.on("pageerror", () => {
    violation = true;
  });
  page.on("framenavigated", (frame) => {
    if (![origin + "/", "about:blank"].includes(frame.url())) violation = true;
  });

  stage = "login";
  await page.goto(origin);
  const email = page.getByLabel("Email address");
  await expect(page.locator(".environment")).toHaveText("Test");
  await email.fill(admin);
  await email.press("Enter");
  const otp = page.getByLabel("Six-digit code");
  await expect(otp).toBeVisible();
  process.stdout.write("code\n");
  const code = (await lines.next()).value;
  assert.match(code, /^\d{6}$/);
  sensitive.push(code);
  await otp.fill(code);
  await otp.press("Enter");

  const entry = page.getByRole("button", { name: /macos/i });
  await expect(entry).toBeVisible();
  await expect(page.locator(".environment")).toHaveText("Test");
  stage = "reports";
  await entry.click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("Empty view");
  const cookies = await context.cookies();
  assert.equal(cookies.length, 1);
  const [session] = cookies;
  assert.equal(session.domain, "admin.getsituate.com");
  assert(
    session.name.startsWith("__Host-") && session.httpOnly && session.secure,
  );
  assert.equal(session.sameSite, "Strict");
  assert.equal(await page.evaluate(() => globalThis.document.cookie), "");
  await page.keyboard.press("Escape");
  await expect(entry).toBeFocused();

  stage = "tokens";
  const tokens = page.getByRole("button", { name: "Report tokens" });
  await tokens.click();
  await dialog.getByRole("button", { name: "Create token" }).click();
  await expect(dialog.locator("code.description")).toHaveText(
    /^sreport_[0-9a-f]{64}$/,
  );
  const id = await dialog.locator("p code").innerText();
  assert.match(id, /^[0-9a-f-]{36}$/);
  await checkStorage(page);
  await page.keyboard.press("Escape");
  await expect(tokens).toBeFocused();
  await tokens.click();
  await expect(dialog.locator("li code")).toHaveText(id);
  await expect(dialog).not.toContainText("sreport_");
  await dialog.getByRole("button", { name: "Revoke" }).click();
  await dialog.getByRole("button", { name: "Revoke" }).click();
  await expect(dialog).toContainText("No active tokens.");
  await page.keyboard.press("Escape");

  stage = "accounts";
  await page.getByRole("button", { name: "Sync accounts" }).click();
  const search = page.getByRole("searchbox");
  await search.fill(owner);
  await search.press("Enter");
  await expect(dialog.getByRole("heading", { name: owner })).toBeVisible();
  await expect(dialog.getByRole("meter")).toBeVisible();
  await page.keyboard.press("Escape");
  await search.fill("missing@example.test");
  await search.press("Enter");
  await expect(dialog).toContainText("No matching account");
  await expect(dialog).not.toContainText(owner);
  await page.keyboard.press("Escape");
  await checkStorage(page);

  stage = "logout";
  await page.getByRole("button", { name: "Sign out" }).click();
  await expect(email).toHaveValue("");
  assert.equal((await context.cookies()).length, 0);
  await page.goto("about:blank");
  await page.goBack();
  await expect(email).toHaveValue("");
  await expect(page.getByRole("searchbox")).toHaveCount(0);
  await expect(page.locator("body")).not.toContainText(owner);
  await expect(page.locator("body")).not.toContainText("Empty view");
  await checkStorage(page);
  assert(!violation);
}

async function checkStorage(page) {
  assert.equal(
    await page.evaluate(() => localStorage.length + sessionStorage.length),
    0,
  );
}

try {
  await run();
  process.stdout.write("passed\n");
} catch {
  process.stdout.write(`${stage}\n`);
  process.exitCode = 1;
} finally {
  input.close();
  await browser?.close();
}
