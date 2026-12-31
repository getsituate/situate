import assert from "node:assert/strict";
import { test } from "node:test";
import { join } from "node:path";
import {
  windowsDownloadPath,
  windowsDownloadsFor,
  windowsInstallerUrl,
  windowsVersion,
} from "./download-fixtures.mjs";

export function checkDownload(browser, origin, proofs) {
  return test("Download availability and installer choices", async () => {
    const release = {
      version: "2.4.6",
      url: "https://getsituate.com/releases/2.4.6/Situate-universal.dmg",
      sha256: "12".repeat(32),
      size: 12345678,
      minimumSystemVersion: "12.0",
      architecture: "universal",
      distribution: "direct",
    };
    const profiles = [390, 1440].flatMap((width) => [
      { width, siteOrigin: origin, artifactOrigin: "https://getsituate.com" },
      {
        width,
        siteOrigin: "https://reboot.getsituate.com",
        artifactOrigin: "https://reboot.getsituate.com",
      },
    ]);
    for (const { width, siteOrigin, artifactOrigin } of profiles) {
      const context = await browser.newContext({
        viewport: { width, height: 900 },
      });
      const requests = [];
      const expectedRelease = {
        ...release,
        url: `${artifactOrigin}/releases/2.4.6/Situate-universal.dmg`,
      };
      let metadata = expectedRelease;
      let responseStatus = 200;
      await context.route("**/*", async (route) => {
        const request = route.request();
        const url = new URL(request.url());
        if (url.origin !== siteOrigin) {
          requests.push(request.url());
          await route.abort();
        } else if (url.pathname === "/releases/current/download.json") {
          assert.equal(request.method(), "GET");
          assert.equal(request.headers().cookie, undefined);
          assert.equal(request.headers().referer, undefined);
          await route.fulfill({
            status: responseStatus,
            contentType: "application/json",
            body: JSON.stringify(metadata),
          });
        } else if (url.pathname === windowsDownloadPath) {
          await route.fulfill({ json: windowsDownloadsFor(artifactOrigin) });
        } else if (siteOrigin !== origin) {
          await route.fulfill({
            response: await route.fetch({
              url: origin + url.pathname + url.search,
            }),
          });
        } else {
          await route.continue();
        }
      });
      const page = await context.newPage();
      try {
        await page.goto(`${siteOrigin}/#download`);
        const link = page.getByRole("link", {
          name: "Download for macOS",
          exact: true,
        });
        await link.waitFor();
        await page.waitForFunction(() =>
          document
            .querySelector('[data-platform="macos"]')
            .hasAttribute("href"),
        );
        assert.equal(await link.getAttribute("href"), expectedRelease.url);
        assert.equal(await link.isEnabled(), true);
        assert.equal(
          (await page.locator("#macos-availability").innerText()).trim(),
          "Version 2.4.6 · macOS 12.0 or later · Apple silicon and Intel",
        );
        await link.focus();
        assert.equal(
          await link.evaluate((element) => document.activeElement === element),
          true,
        );
        assert.equal(await page.locator("[data-waitlist-platform]").count(), 3);
        assert.equal(
          await page.evaluate(
            () => document.documentElement.scrollWidth <= innerWidth + 1,
          ),
          true,
        );
        assert.equal(
          requests.some((url) => url.startsWith("https://getsituate.com/")),
          false,
          "metadata alone must not fetch an artifact or contact production",
        );
        for (const [payload, status] of [
          [{ ...expectedRelease, url: "https://evil.example/App.dmg" }, 200],
          [
            {
              ...expectedRelease,
              url: `${artifactOrigin === "https://getsituate.com" ? "https://reboot.getsituate.com" : "https://getsituate.com"}/releases/2.4.6/Situate-universal.dmg`,
            },
            200,
          ],
          [
            {
              ...expectedRelease,
              minimumSystemVersion: "<img src=x onerror=alert(1)>",
            },
            200,
          ],
          [{ ...expectedRelease, distribution: "external" }, 200],
          [null, 503],
          [null, 404],
        ]) {
          metadata = payload;
          responseStatus = status;
          await page.reload();
          await page.waitForLoadState("networkidle");
          assert.equal(await link.getAttribute("href"), null);
          assert.equal(await link.getAttribute("aria-disabled"), "true");
          assert.match(
            await page.locator("#macos-availability").innerText(),
            /currently unavailable/,
          );
          assert.equal(
            await page.locator("#macos-availability img").count(),
            0,
          );
        }
        assert.deepEqual(
          requests,
          [],
          "download discovery must not contact external services",
        );
      } finally {
        await context.close();
      }
    }

    const profilesBySystem = [
      {
        name: "macos",
        platform: "MacIntel",
        userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)",
        title: "Situate for macOS",
      },
      {
        name: "ios",
        platform: "iPhone",
        userAgent: "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X)",
        title: "Situate for iOS",
      },
      {
        name: "ios",
        platform: "MacIntel",
        maxTouchPoints: 5,
        userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)",
        title: "Situate for iOS",
        screenshot: "ipad",
      },
      {
        name: "windows",
        platform: "Win32",
        userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64)",
        title: "Situate for Windows",
      },
      {
        name: "android",
        platform: "Linux armv8l",
        userAgent: "Mozilla/5.0 (Linux; Android 15)",
        title: "Situate for Android",
      },
      {
        name: "linux",
        platform: "Linux x86_64",
        userAgent: "Mozilla/5.0 (X11; Linux x86_64)",
        title: "Situate for Linux",
      },
      {
        name: null,
        platform: "",
        userAgent: "Unknown browser",
        screenshot: "unknown",
      },
      {
        name: null,
        platform: "Linux x86_64",
        userAgent: "Mozilla/5.0 (X11; CrOS x86_64)",
        screenshot: "chromeos",
      },
      { name: null, javaScriptEnabled: false, screenshot: "no-js" },
    ];
    for (const profile of profilesBySystem) {
      for (const width of [320, 390, 1440]) {
        const context = await browser.newContext({
          viewport: { width, height: 1000 },
          userAgent: profile.userAgent,
          javaScriptEnabled: profile.javaScriptEnabled !== false,
          reducedMotion: "reduce",
        });
        await context.addInitScript(({ platform, maxTouchPoints = 0 }) => {
          Object.defineProperty(navigator, "platform", { value: platform });
          Object.defineProperty(navigator, "maxTouchPoints", {
            value: maxTouchPoints,
          });
          Object.defineProperty(navigator, "userAgentData", {
            value: undefined,
          });
        }, profile);
        const external = [];
        await context.route("**/*", async (route) => {
          if (
            !route
              .request()
              .url()
              .startsWith(origin + "/")
          ) {
            external.push(route.request().url());
            await route.abort();
          } else {
            await route.continue();
          }
        });
        const page = await context.newPage();
        const errors = [];
        page.on("pageerror", (error) => errors.push(error.message));
        try {
          await page.goto(origin + "/#download");
          const featured = page.locator(".download-featured");
          assert.equal(await featured.isVisible(), Boolean(profile.name));
          assert.equal(
            await page.locator("[data-download-platform]").count(),
            5,
          );
          assert.equal(
            await page.locator(".download-platforms > article").count(),
            profile.name ? 4 : 5,
          );
          if (profile.name) {
            assert.equal(
              await featured.locator("h3").innerText(),
              profile.title,
            );
            assert.equal(
              await featured
                .locator("article")
                .getAttribute("data-download-platform"),
              profile.name,
            );
            const action = featured.locator(".download-button").first();
            const featureBounds = await featured.boundingBox();
            const actionBounds = await action.boundingBox();
            assert.ok(
              actionBounds.x >= featureBounds.x &&
                actionBounds.x + actionBounds.width <=
                  featureBounds.x + featureBounds.width + 1,
              "primary action fits the invitation",
            );
            assert.equal(
              await page.locator("#platform-waitlist-status").innerText(),
              "",
            );
            if (profile.name === "macos") {
              assert.equal(await action.getAttribute("href"), null);
              assert.equal(await action.getAttribute("aria-disabled"), "true");
            } else if (profile.name === "windows") {
              assert.equal(await featured.getByRole("button").count(), 2);
              assert.equal(
                await featured.locator(".is-recommended").count(),
                0,
              );
            } else {
              assert.equal(
                await action.getAttribute("href"),
                "#platform-waitlist",
              );
              await action.focus();
              await page.keyboard.press("Enter");
              assert.match(
                await page.locator("#platform-waitlist-status").innerText(),
                /selected/i,
              );
              assert.equal(
                await page.locator("#platform-waitlist-form script").count(),
                0,
              );
              await page.goto(origin + "/#download");
              await page.reload();
            }
          }
          assert.equal(
            await page.evaluate(
              () => document.documentElement.scrollWidth <= innerWidth + 1,
            ),
            true,
          );
          assert.equal(
            await page
              .locator(".download-options img, .download-options svg")
              .count(),
            0,
          );
          assert.deepEqual(external, []);
          assert.deepEqual(errors, []);
          const art = page.locator(".download-art");
          assert.equal(await art.getAttribute("aria-hidden"), "true");
          assert.equal(await art.locator('img[alt=""]').count(), 4);
          if (width <= 650) {
            const artBounds = await art.boundingBox();
            const invitationBounds = await page
              .locator(".download-invitation")
              .boundingBox();
            assert.ok(
              artBounds.y >= invitationBounds.y + invitationBounds.height,
            );
          }
          if (proofs) {
            await page
              .locator("#download")
              .evaluate((element) =>
                element.scrollIntoView({ block: "start", behavior: "instant" }),
              );
            await page.screenshot({
              path: join(
                proofs,
                `downloads-${profile.screenshot || profile.name}-${width}.png`,
              ),
            });
          }
        } finally {
          await context.close();
        }
      }
    }
    await checkWindowsDownload(browser, origin);
  });
}

async function checkWindowsDownload(browser, origin) {
  const siteOrigin = "https://getsituate.com";
  const windowsDownloads = windowsDownloadsFor(siteOrigin);
  const profiles = [
    {
      width: 1440,
      hints: { architecture: "x86", bitness: "64", wow64: false },
      expected: "x64",
    },
    {
      width: 320,
      hints: { architecture: "arm", bitness: "64", wow64: false },
      expected: "arm64",
    },
    { width: 390, hints: { architecture: "x86", bitness: "32", wow64: true } },
    { width: 390, hints: { architecture: "arm" } },
    { width: 390, rejectHints: true },
  ];
  for (const profile of profiles) {
    const context = await browser.newContext({
      viewport: { width: profile.width, height: 900 },
      reducedMotion: "reduce",
    });
    try {
      await context.addInitScript(({ hints, rejectHints }) => {
        Object.defineProperty(navigator, "userAgentData", {
          value: {
            platform: "Windows",
            async getHighEntropyValues() {
              if (rejectHints) throw new Error("Unavailable");
              return hints;
            },
          },
        });
      }, profile);
      let descriptor = windowsDownloads;
      let responseStatus = 200;
      const downloads = [];
      await context.route("**/*", async (route) => {
        const request = route.request();
        const url = new URL(request.url());
        if (url.origin === siteOrigin && url.pathname === windowsDownloadPath) {
          assert.equal(request.headers().cookie, undefined);
          assert.equal(request.headers().referer, undefined);
          await route.fulfill({ status: responseStatus, json: descriptor });
        } else if (
          [windowsInstallerUrl("x64"), windowsInstallerUrl("arm64")].includes(
            url.href,
          )
        ) {
          assert.equal(request.headers().referer, undefined);
          downloads.push(url.href);
          await route.fulfill({
            headers: {
              "content-disposition": "attachment; filename=fixture.exe",
            },
            contentType: "application/octet-stream",
            body: "synthetic installer",
          });
        } else if (url.origin === siteOrigin) {
          await route.fulfill({
            response: await route.fetch({
              url: origin + url.pathname + url.search,
            }),
          });
        } else {
          await route.abort();
          assert.fail(`Unexpected external request: ${url.href}`);
        }
      });
      const page = await context.newPage();
      await page.goto(siteOrigin + "/#download");
      await page.evaluate(() => {
        window.downloadEvents = [];
        window.situateAnalytics = {
          capture: (...args) => window.downloadEvents.push(args),
        };
      });
      const windows = page.locator(
        '.download-featured [data-download-platform="windows"]',
      );
      const buttons = windows.getByRole("button");
      const x64 = windows.getByRole("button", { name: "Download x64" });
      const arm64 = windows.getByRole("button", { name: "Download ARM64" });
      const dialog = page.getByRole("dialog");
      const confirmLink = page.locator("[data-download-confirm]");
      await page.waitForFunction(() =>
        [...document.querySelectorAll("[data-windows-architecture]")].every(
          (button) => !button.disabled,
        ),
      );
      assert.equal(
        await windows.locator("[role=status]").innerText(),
        `Version ${windowsVersion} · Windows 10 (22H2) or later`,
      );
      assert.equal(await x64.isEnabled(), true);
      assert.equal(await arm64.isEnabled(), true);
      assert.equal(await confirmLink.getAttribute("href"), null);
      assert.equal(
        await windows.locator(".is-recommended").count(),
        profile.expected ? 1 : 0,
      );
      if (!profile.expected) continue;
      assert.equal(
        await buttons.first().getAttribute("data-windows-architecture"),
        profile.expected,
      );
      assert.equal(
        await buttons.first().getAttribute("aria-describedby"),
        "windows-download-recommendation",
      );
      const [chosen, other, label] =
        profile.expected === "x64"
          ? [x64, arm64, "x64"]
          : [arm64, x64, "ARM64"];
      await chosen.press("Enter");
      await dialog.waitFor();
      assert.equal(
        await dialog.getByRole("heading").innerText(),
        `Download for Windows (${label})`,
      );
      assert.match(
        await dialog.innerText(),
        /isn’t signed yet.*security warning or block installation/s,
      );
      assert.match(
        await dialog.innerText(),
        /local workspaces on Windows, but not the sync pilot.*future release/s,
      );
      assert.equal(
        await dialog
          .getByRole("button", { name: "Cancel" })
          .evaluate((button) => button === document.activeElement),
        true,
      );
      assert.equal(
        await page.evaluate(
          () => document.documentElement.scrollWidth <= innerWidth + 1,
        ),
        true,
      );
      assert.deepEqual(
        downloads,
        [],
        "opening the dialog does not start a download",
      );
      await page.keyboard.press("Escape");
      await dialog.waitFor({ state: "hidden" });
      assert.equal(
        await chosen.evaluate((button) => button === document.activeElement),
        true,
      );
      await other.click();
      await dialog.getByRole("button", { name: "Cancel" }).click();
      assert.equal(
        await other.evaluate((button) => button === document.activeElement),
        true,
      );
      assert.deepEqual(
        downloads,
        [],
        "dismissing the dialog does not download anything",
      );
      assert.deepEqual(await page.evaluate(() => window.downloadEvents), []);
      await chosen.click();
      const [download] = await Promise.all([
        page.waitForEvent("download"),
        dialog.getByRole("link", { name: "Download installer" }).click(),
      ]);
      assert.equal(download.url(), windowsInstallerUrl(profile.expected));
      assert.deepEqual(downloads, [windowsInstallerUrl(profile.expected)]);
      assert.deepEqual(await page.evaluate(() => window.downloadEvents), [
        ["download_clicked", { platform: "windows", version: windowsVersion }],
      ]);
      await dialog.waitFor({ state: "hidden" });

      if (profile.expected === "x64") {
        await other.click();
        descriptor = null;
        responseStatus = 503;
        await page.evaluate(() =>
          window.dispatchEvent(
            new PageTransitionEvent("pageshow", { persisted: true }),
          ),
        );
        await dialog.waitFor({ state: "hidden" });
        assert.equal(await confirmLink.getAttribute("href"), null);
        assert.equal(await x64.isDisabled(), true);
        assert.equal(await arm64.isDisabled(), true);
        for (const payload of [
          { ...windowsDownloads, version: `${windowsVersion} ` },
          {
            ...windowsDownloads,
            installers: { x64: windowsDownloads.installers.x64 },
          },
          ...[
            { url: windowsInstallerUrl("x64") },
            { url: windowsInstallerUrl("arm64") + "?track=1" },
            { url: windowsInstallerUrl("arm64").replace("/2.4.6/", "/2.4.5/") },
            {
              url: windowsInstallerUrl(
                "arm64",
                "https://reboot.getsituate.com",
              ),
            },
            {
              url: "https://github.com/getsituate/situate/releases/download/v2.4.6/Situate-2.4.6-windows-arm64-setup.exe",
            },
            { size: 0 },
            { sha256: "invalid" },
          ].map((overrides) => ({
            ...windowsDownloads,
            installers: {
              ...windowsDownloads.installers,
              arm64: { ...windowsDownloads.installers.arm64, ...overrides },
            },
          })),
        ]) {
          descriptor = payload;
          responseStatus = 200;
          await page.reload();
          await page.waitForLoadState("networkidle");
          assert.equal(
            await page
              .getByRole("button", { name: "Download x64" })
              .isDisabled(),
            true,
          );
          assert.equal(
            await page
              .getByRole("button", { name: "Download ARM64" })
              .isDisabled(),
            true,
          );
          assert.match(
            await page.locator("#windows-availability").innerText(),
            /currently unavailable/,
          );
          assert.equal(await confirmLink.getAttribute("href"), null);
        }
        assert.deepEqual(downloads, [windowsInstallerUrl("x64")]);
      }
    } finally {
      await context.close();
    }
  }
}
