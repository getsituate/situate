import { test, expect, type Page } from "@playwright/test";

const email = "case@example.invalid";
const row = {
  id: "00000000-0000-4000-8000-000000000001",
  receivedAt: 1740000000000,
  appVersion: "1.2.3",
  platform: "Windows",
};
const account = {
  id: "sample-id",
  email,
  devices: 4,
  sessions: 2,
  activeCopies: 3,
  usedBytes: 1536,
  stagedBytes: 512,
  limitBytes: 2048,
};
const markup = '<img src="https://invalid.example/" onerror="alert(1)">';
const details = {
  ...row,
  platformVersion: "11",
  architecture: "x64",
  incidents: [],
  events: Array.from({ length: 80 }, () => ({
    event: "sync.request",
    level: "warn",
    category: "sync",
    occurredAt: row.receivedAt,
    httpStatus: 503,
  })),
};
const report = {
  ...row,
  details,
  description: markup + "\n" + "X".repeat(1600),
};
async function start(page: Page, signedIn = true, expiresIn = 1800) {
  const url = process.env.SITUATE_BROWSER_URL;
  if (!url) throw new Error("Missing local server");
  const foreign: string[] = [];
  await page.route("**/*", async (route) => {
    const request = route.request();
    const target = new URL(request.url());
    if (target.origin !== url) {
      foreign.push(target.origin);
      await route.abort();
      return;
    }
    if (!target.pathname.startsWith("/api/")) return route.continue();
    expect(request.method()).toBe("POST");
    expect(target.search).toBe("");
    const body = request.postDataJSON();
    const name = target.pathname.slice(5);
    switch (name) {
      case "session":
        return signedIn
          ? route.fulfill({ json: { expiresIn } })
          : route.fulfill({ status: 401 });
      case "code":
        return route.fulfill({ json: { challengeId: "test" } });
      case "verify":
        signedIn = body.code === "000123";
        return signedIn
          ? route.fulfill({ json: { expiresIn } })
          : route.fulfill({ status: 401 });
      case "logout":
        signedIn = false;
        return route.fulfill({ status: 204 });
      case "reports":
        return route.fulfill({
          json: body.after
            ? { items: [{ ...row, id: "last" }], next: null }
            : {
                items: Array.from({ length: 25 }, (_, index) => ({
                  ...row,
                  id: row.id + index,
                })),
                next: "second",
              },
        });
      case "report":
        return route.fulfill({ json: report });
      case "accounts":
        return route.fulfill({
          json: {
            items: [{ id: account.id, maskedEmail: "c***@example.invalid" }],
            next: null,
          },
        });
      case "account":
        return [email, account.id].includes(body.query)
          ? route.fulfill({ json: account })
          : route.fulfill({ status: 404 });
      default:
        throw new Error("Unexpected request");
    }
  });
  await page.goto(url);
  return foreign;
}
test.use({ locale: "de-DE" });

for (const marked of [true, false]) {
  test(`session headers identify ${marked ? "test" : "production"} before sign-in`, async ({
    page,
  }) => {
    const local = process.env.SITUATE_BROWSER_URL;
    if (!local) throw new Error("Missing local server");
    const origin = "https://admin.getsituate.com";
    await page.routeWebSocket("**/*", () => {});
    await page.route("**/*", async (route) => {
      const url = new URL(route.request().url());
      if (url.origin !== origin) return route.abort();
      if (url.pathname === "/api/session")
        return route.fulfill({
          status: 401,
          headers: marked ? { "X-Situate-Environment": "test" } : {},
        });
      if (url.pathname.startsWith("/api/")) return route.abort();
      const response = await route.fetch({
        url: local + url.pathname + url.search,
        maxRedirects: 0,
      });
      return route.fulfill({ response });
    });
    await page.addInitScript(() => localStorage.setItem("environment", "test"));
    await page.goto(origin + "/?environment=test");
    await expect(page.getByLabel("Email address")).toBeVisible();
    await expect(page.locator(".environment")).toHaveText(
      marked ? "Test" : "Production",
    );
  });
}

test("a failed resend preserves both challenges until the address changes", async ({
  page,
}) => {
  await page.clock.install();
  await start(page, false);
  let sends = 0;
  await page.route("**/api/code", (route) => {
    sends++;
    if (sends === 3) return route.fulfill({ status: 429 });
    return route.fulfill({ json: { challengeId: `challenge-${sends}` } });
  });
  const attempts: unknown[] = [];
  await page.route("**/api/verify", (route) => {
    attempts.push(route.request().postDataJSON());
    return route.fulfill({ status: 401 });
  });
  const address = page.getByLabel("Email address");
  const code = page.getByLabel("Six-digit code");
  const resend = page.getByRole("button", { name: /Request another code/ });
  async function verify() {
    await code.fill("001234");
    await code.press("Enter");
    await expect(page.getByRole("alert")).toContainText("incorrect");
  }

  await address.fill(email);
  await address.press("Enter");
  await verify();
  await page.clock.fastForward(60000);
  await resend.click();
  await expect(resend).toContainText(/\d+ s/);
  await page.clock.fastForward(60000);
  await resend.click();
  await page.getByRole("button", { name: "Close" }).click();
  await verify();
  await page.getByRole("button", { name: "Change address" }).click();
  await address.fill("other@example.invalid");
  await address.press("Enter");
  await verify();
  expect(attempts).toEqual([
    { challengeId: "challenge-1", code: "001234" },
    {
      challengeId: "challenge-2",
      code: "001234",
      previousChallengeId: "challenge-1",
    },
    { challengeId: "challenge-4", code: "001234" },
  ]);
});

test("sign in, inspect a report by keyboard, search and sign out", async ({
  page,
}) => {
  const logs: string[] = [];
  page.on("console", (message) => logs.push(message.text()));
  const foreign = await start(page, false);
  await page.getByLabel("Email address").fill("admin@example.invalid");
  await page.keyboard.press("Enter");
  await page.getByLabel("Six-digit code").fill("123456");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("alert")).toContainText("incorrect");
  await page.getByLabel("Six-digit code").fill("000123");
  await page.keyboard.press("Enter");
  const entry = page.getByRole("button", { name: /Windows/ }).nth(19);
  await entry.focus();
  const scroll = await page.evaluate(() => scrollY);
  await page.keyboard.press("Enter");
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText(markup);
  await expect(dialog.locator("img")).toHaveCount(0);
  await dialog.locator("summary").first().click();
  await expect(dialog.getByText("503").first()).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(entry).toBeFocused();
  expect(await page.evaluate(() => scrollY)).toBe(scroll);
  await page.getByRole("button", { name: "Next" }).click();
  await expect(page.getByText("last", { exact: false })).toBeVisible();
  await page.getByRole("button", { name: "Previous" }).click();
  await expect(entry).toBeVisible();
  await page.getByRole("button", { name: "Sync accounts" }).click();
  await expect(page.getByText("c***@example.invalid")).toBeVisible();
  const query = page.getByRole("searchbox");
  await query.fill(email);
  await query.press("Enter");
  await expect(dialog).toContainText(email);
  await expect(dialog).toContainText("1.5 KiB");
  await expect(dialog).toContainText("512 B");
  await page.keyboard.press("Escape");
  await query.fill("missing");
  await query.press("Enter");
  await expect(dialog).toContainText("No matching account");
  await expect(dialog).not.toContainText(email);
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Sign out" }).click();
  await expect(page.getByLabel("Email address")).toHaveValue("");
  await page.goto("about:blank");
  await page.goBack();
  await expect(page.getByLabel("Email address")).toHaveValue("");
  await expect(page.locator("body")).not.toContainText(email);
  expect(foreign).toEqual([]);
  expect(logs.join("")).not.toContain("example.invalid");
  expect(new URL(page.url()).search).toBe("");
  expect(
    await page.evaluate(() => [localStorage.length, sessionStorage.length]),
  ).toEqual([0, 0]);
});
test("the portal stays in English and reflows in narrow windows", async ({
  page,
}) => {
  await page.setViewportSize({ width: 320, height: 560 });
  await start(page);
  await expect(page.locator("html")).toHaveAttribute("lang", "en");
  await expect(
    page.getByRole("heading", { name: "Bug reports" }),
  ).toBeVisible();
  await expect(page.getByRole("combobox")).toHaveCount(0);
  await page
    .getByRole("button", { name: /Windows/ })
    .first()
    .click();
  await expect(page.getByRole("dialog")).toContainText(markup);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(
    320,
  );
  expect(
    await page
      .getByRole("dialog")
      .evaluate((el) => el.scrollWidth === el.clientWidth),
  ).toBe(true);
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Sync accounts" }).click();
  await page.getByRole("button", { name: /sample-id/ }).click();
  await expect(page.getByRole("dialog")).toContainText("1.5 KiB");
});
test("recover from throttling without exposing the address", async ({
  page,
}) => {
  await start(page, false);
  await page.route(
    "**/api/code",
    (route) => route.fulfill({ status: 429, headers: { "Retry-After": "42" } }),
    { times: 1 },
  );
  const input = page.getByLabel("Email address");
  await input.fill("admin@example.invalid");
  await input.press("Enter");
  await expect(page.getByRole("dialog")).toContainText("42 s");
  await page.keyboard.press("Escape");
  await expect(input).toBeFocused();
  await input.press("Enter");
  await expect(page.getByLabel("Six-digit code")).toBeVisible();
  await expect(page.getByText("admin@example.invalid")).toHaveCount(0);
});
test("unavailable reports, denied accounts and expired sessions", async ({
  page,
}) => {
  await start(page);
  await page.route("**/api/report", (route) => route.fulfill({ status: 404 }));
  await page
    .getByRole("button", { name: /Windows/ })
    .first()
    .click();
  await expect(page.getByRole("alert")).toContainText("no longer available");
  await page.keyboard.press("Escape");
  await page.route(
    "**/api/accounts",
    (route) => route.fulfill({ status: 403 }),
    { times: 1 },
  );
  await page.getByRole("button", { name: "Sync accounts" }).click();
  await expect(page.getByRole("alert")).toContainText("access");
  await page.getByRole("button", { name: "Try again" }).click();
  await page.route("**/api/account", (route) => route.fulfill({ status: 401 }));
  await page.getByRole("button", { name: /sample-id/ }).click();
  await expect(page.getByRole("status")).toContainText("session has ended");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.locator("body")).not.toContainText("sample-id");
});
for (const status of [404, 401]) {
  test(`account 404 clears protected data when session returns ${status}`, async ({
    page,
  }) => {
    await start(page);
    await page.getByRole("button", { name: "Sync accounts" }).click();
    await expect(page.getByText("c***@example.invalid")).toBeVisible();
    await page.route("**/api/session", (route) => route.fulfill({ status }));
    const check = page.waitForRequest("**/api/session");
    const query = page.getByRole("searchbox");
    await query.fill("missing");
    await query.press("Enter");
    await check;
    await expect(page.getByRole("status")).toContainText("session has ended");
    await expect(
      page.locator("#detail-heading, input[type=search], nav"),
    ).toHaveCount(0);
    await expect(page.locator("body")).not.toContainText(account.id);
  });
}

for (const failure of ["503", "network"]) {
  test(`account 404 locks the directory after a session ${failure} failure`, async ({
    page,
  }) => {
    await start(page);
    await page.getByRole("button", { name: "Sync accounts" }).click();
    await expect(page.getByText("c***@example.invalid")).toBeVisible();
    await page.route(
      "**/api/session",
      (route) =>
        failure === "503" ? route.fulfill({ status: 503 }) : route.abort(),
      { times: 1 },
    );
    const query = page.getByRole("searchbox");
    await query.fill("missing");
    await query.press("Enter");
    await expect(page.getByRole("alert")).toContainText(
      "may still be signed in",
    );
    await expect(page.locator("nav, dialog, input")).toHaveCount(0);
    await expect(page.locator("body")).not.toContainText(account.id);
    await expect(page.getByText(/session has ended/)).toHaveCount(0);
    const retry = page.getByRole("button", { name: "Check session again" });
    const logout = page.getByRole("button", { name: "Sign out" });
    await expect(retry).toBeFocused();
    await expect(logout).toBeVisible();
    if (failure === "network") {
      await page.keyboard.press("Tab");
      await expect(logout).toBeFocused();
      await page.keyboard.press("Enter");
      await expect(page.getByLabel("Email address")).toBeFocused();
      await page.reload();
      await expect(page.getByLabel("Email address")).toBeFocused();
      return;
    }
    const pending = page.waitForRequest("**/api/session");
    let release!: () => void;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    await page.route("**/api/session", async (route) => {
      await gate;
      await route.fallback();
    });
    await page.keyboard.press("Enter");
    await pending;
    await expect(page.getByRole("status")).toContainText("Loading");
    await expect(page.locator("nav, dialog, input")).toHaveCount(0);
    release();
    await expect(
      page.getByRole("heading", { name: "Bug reports" }),
    ).toBeFocused();
    await expect(page.getByText(/Windows/).first()).toBeVisible();
  });
}

test("a failed session check on reload keeps sign-out available", async ({
  page,
}) => {
  await start(page);
  await expect(page.getByText(/Windows/).first()).toBeVisible();
  await page.setViewportSize({ width: 320, height: 640 });
  await page.route(
    "**/api/session",
    (route) => route.fulfill({ status: 503 }),
    {
      times: 1,
    },
  );
  await page.reload();
  await expect(
    page.getByRole("button", { name: "Check session again" }),
  ).toBeFocused();
  await expect(page.locator("nav, dialog, input")).toHaveCount(0);
  await expect(page.getByRole("alert")).toContainText(
    "You may still be signed in.",
  );
  await page.getByRole("button", { name: "Sign out" }).click();
  await expect(page.getByRole("textbox")).toBeFocused();
});

test("a list 404 ends access without treating it as an empty page", async ({
  page,
}) => {
  await start(page);
  await expect(page.getByText(/Windows/).first()).toBeVisible();
  await page.route("**/api/accounts", (route) =>
    route.fulfill({ status: 404 }),
  );
  await page.getByRole("button", { name: "Sync accounts" }).click();
  await expect(page.getByRole("status")).toContainText("session has ended");
  await expect(page.locator("nav, input[type=search]")).toHaveCount(0);
});

for (const restored of [false, true]) {
  test(
    restored
      ? "a late denial cannot end a restored session"
      : "a late session confirmation cannot replace a newer report",
    async ({ page }) => {
      await start(page);
      await page.route(
        "**/api/report",
        (route) => route.fulfill({ status: 404 }),
        {
          times: 1,
        },
      );
      let release!: () => void;
      const gate = new Promise<void>((resolve) => {
        release = resolve;
      });
      await page.route(
        "**/api/session",
        async (route) => {
          await gate;
          await route.fulfill(
            restored ? { status: 404 } : { json: { expiresIn: 1800 } },
          );
        },
        { times: 1 },
      );
      const check = page.waitForRequest("**/api/session");
      const rows = page.getByRole("button", { name: /Windows/ });
      await rows.first().click();
      await check;
      if (restored) {
        await page.evaluate(() => {
          window.dispatchEvent(
            new PageTransitionEvent("pagehide", { persisted: true }),
          );
          window.dispatchEvent(
            new PageTransitionEvent("pageshow", { persisted: true }),
          );
        });
      } else await page.keyboard.press("Escape");
      await rows.nth(1).click();
      const dialog = page.getByRole("dialog");
      await expect(dialog).toContainText(markup);
      const late = page.waitForResponse("**/api/session");
      release();
      expect((await late).status()).toBe(restored ? 404 : 200);
      await expect(dialog).toContainText(markup);
      await page.keyboard.press("Escape");
      await expect(rows.nth(1)).toBeFocused();
    },
  );
}

test("logout clears the directory even if the request fails", async ({
  page,
}) => {
  await start(page);
  await expect(
    page.getByRole("button", { name: /Windows/ }).first(),
  ).toBeVisible();
  await page.route("**/api/logout", (route) => route.fulfill({ status: 503 }), {
    times: 1,
  });
  await page.getByRole("button", { name: "Sign out" }).click();
  await expect(page.getByRole("alert")).toContainText("Could not confirm");
  await expect(page.locator("body")).not.toContainText(row.id);
  await page.getByRole("button", { name: "Sign out" }).click();
  await expect(page.getByLabel("Email address")).toHaveValue("");
});
test("history restoration waits for a new session and discards late account data", async ({
  page,
}) => {
  await start(page);
  await page.getByRole("button", { name: "Sync accounts" }).click();
  const search = page.getByRole("searchbox");
  await search.fill(email);
  let releaseAccount!: () => void;
  const accountGate = new Promise<void>((resolve) => {
    releaseAccount = resolve;
  });
  await page.route("**/api/account", async (route) => {
    await accountGate;
    await route.fulfill({ json: account });
  });
  const pending = page.waitForRequest("**/api/account");
  await search.press("Enter");
  await pending;
  await expect(page.getByRole("dialog")).toContainText("Loading");

  let releaseSession!: () => void;
  const sessionGate = new Promise<void>((resolve) => {
    releaseSession = resolve;
  });
  await page.route("**/api/session", async (route) => {
    await sessionGate;
    await route.fulfill({ status: 401 });
  });
  const requests: string[] = [];
  page.on("request", (request) =>
    requests.push(new URL(request.url()).pathname),
  );
  const cleared = await page.evaluate(() => {
    window.dispatchEvent(
      new PageTransitionEvent("pagehide", { persisted: true }),
    );
    return (
      !document.querySelector("dialog, input") &&
      !document.body.textContent?.includes("sample-id")
    );
  });
  expect(cleared).toBe(true);
  const checking = page.waitForRequest("**/api/session");
  await page.evaluate(() =>
    window.dispatchEvent(
      new PageTransitionEvent("pageshow", { persisted: true }),
    ),
  );
  await checking;
  const late = page.waitForResponse("**/api/account");
  releaseAccount();
  await (await late).finished();
  await expect(page.getByRole("status")).toContainText("Loading");
  await expect(page.locator("body")).not.toContainText(email);
  await expect(page.locator("dialog, input")).toHaveCount(0);
  releaseSession();
  await expect(page.getByLabel("Email address")).toHaveValue("");
  await expect(page.locator("body")).not.toContainText(account.id);
  expect(requests.filter((path) => path.startsWith("/api/"))).toEqual([
    "/api/session",
  ]);
});

test("expiry discards a late detail response", async ({ page }) => {
  await page.clock.install();
  await start(page, true, 90);
  let release!: () => void;
  const delayed = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route("**/api/report", async (route) => {
    await delayed;
    await route.fulfill({ json: report });
  });
  await page
    .getByRole("button", { name: /Windows/ })
    .first()
    .click();
  await expect(page.getByRole("dialog")).toContainText("Loading");
  await page.clock.fastForward(91000);
  await expect(page.getByRole("status")).toContainText("session has ended");
  const done = page.waitForResponse("**/api/report");
  release();
  await done;
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.locator("body")).not.toContainText(row.id);
});
