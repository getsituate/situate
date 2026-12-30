import assert from "node:assert/strict";
import { test } from "node:test";
import { join } from "node:path";

async function inspectIntroduction(page) {
  assert.equal(
    (await page.locator("#product-title").innerText())
      .replace(/\s+/g, " ")
      .trim(),
    "Turn a useful answer into a weekly review.",
  );
  assert.deepEqual(
    await page
      .locator(".product-contents a")
      .evaluateAll((links) => links.map((a) => a.hash)),
    ["#delivery", "#briefing", "#dashboard"],
  );
  assert.ok(await page.locator(".product-example .review-sheet").isVisible());
  assert.equal(await page.locator(".cases article:visible").count(), 3);
  assert.match(
    await page.locator("#choices").innerText(),
    /Cloud providers can receive/,
  );
  const layout = await page.evaluate(() => {
    const rect = (selector) =>
      document.querySelector(selector).getBoundingClientRect();
    return {
      heading: rect("#product-title"),
      example: rect(".product-example"),
      links: rect(".product-contents"),
      width: innerWidth,
    };
  });
  assert.ok(layout.example.bottom < layout.links.top);
  if (layout.width > 900) assert.ok(layout.example.left > layout.heading.right);
  else assert.ok(layout.heading.bottom < layout.example.top);
}
export function checkProduct(browser, origin, proofs, inspect) {
  return test("Product examples, navigation and image viewer", async () => {
    for (const width of [1440, 1280, 1101, 1100, 768, 390, 320]) {
      const context = await browser.newContext({
        viewport: { width, height: 900 },
        reducedMotion: "reduce",
      });
      try {
        const page = await context.newPage();
        const failures = [];
        page.on("pageerror", (error) => failures.push(error.message));
        page.on("request", (request) => {
          if (!request.url().startsWith(origin)) failures.push(request.url());
        });
        page.on("response", (response) => {
          if (
            response.status() >= 400 &&
            !(
              response.status() === 404 &&
              [
                "/releases/current/download.json",
                "/releases/windows/current/download.json",
              ].some((path) => response.url() === origin + path)
            )
          )
            failures.push(response.url());
        });
        await page.goto(`${origin}/product.html`);
        await inspect(page, `product/${width}`);
        await inspectIntroduction(page);
        await page.screenshot({
          path: join(proofs, `product-intro-${width}.png`),
        });
        assert.equal(
          await page.locator(".header [aria-current=page]").count(),
          2,
        );
        assert.equal(await page.locator(".screen-viewer").count(), 1);
        assert.equal(await page.locator("#platform-waitlist").count(), 0);
        await page.screenshot({
          path: join(proofs, `product-${width}.png`),
          fullPage: true,
        });
        for (const [selector, actualWidth] of [
          ["#delivery", 684],
          ["#briefing", 700],
          ["#dashboard", 590],
        ]) {
          const opener = page.locator(selector + " a[data-viewer]");
          await opener.press("Enter");
          const dialog = page.getByRole("dialog");
          assert.ok(await dialog.isVisible());
          assert.equal(
            await dialog.locator("img").getAttribute("src"),
            origin + (await opener.getAttribute("href")),
          );
          await page.locator(".viewer-zoom").click();
          assert.equal(
            await dialog.locator("img").evaluate((img) => img.width),
            actualWidth,
          );
          await page.keyboard.press("Escape");
          await page.waitForFunction(
            () => document.documentElement.style.overflow === "",
          );
          assert.ok(
            await opener.evaluate((link) => link === document.activeElement),
          );
        }
        for (const id of ["delivery", "briefing", "dashboard"]) {
          const chapter = page.locator(`.product-contents a[href="#${id}"]`);
          await chapter.focus();
          await page.keyboard.press("Enter");
          await page.waitForURL(`${origin}/product.html#${id}`);
          assert.ok(
            await page
              .locator(`#${id}`)
              .evaluate(
                (element) =>
                  element.getBoundingClientRect().top >=
                  document.querySelector(".header").getBoundingClientRect()
                    .bottom,
              ),
          );
        }
        assert.equal(
          await page.evaluate(
            () =>
              document
                .getAnimations()
                .filter((animation) => animation.playState === "running")
                .length,
          ),
          0,
        );
        await page.locator(".ending .button").click();
        await page.waitForURL(`${origin}/#download`);
        assert.equal(await page.locator("[data-download-platform]").count(), 5);
        assert.equal(
          await page.locator('.download-button[aria-disabled="true"]').count(),
          1,
        );
        await page.goBack();
        await page.waitForURL(`${origin}/product.html#dashboard`);
        await page.locator(".header .wordmark").click();
        await page.waitForURL(`${origin}/`);
        if (width <= 900) await page.locator(".mobile-menu summary").click();
        await page
          .locator('.header nav:visible a[href="/product.html"]')
          .click();
        await page.waitForURL(`${origin}/product.html`);
        assert.ok(
          !(await page.locator(".mobile-menu").evaluate((menu) => menu.open)),
        );
        if (width <= 900) await page.locator(".mobile-menu summary").click();
        await page.locator('.header nav:visible a[href="/"]').click();
        await page.waitForURL(`${origin}/`);
        assert.ok(
          !(await page.locator(".mobile-menu").evaluate((menu) => menu.open)),
        );
        await page.goBack();
        await page.waitForURL(`${origin}/product.html`);
        if (width <= 900) await page.locator(".mobile-menu summary").click();
        await page.locator(".nav-action").click();
        await page.waitForURL(`${origin}/#download`);
        assert.deepEqual(failures, []);
      } finally {
        await context.close();
      }
    }

    for (const width of [1440, 390, 320]) {
      const context = await browser.newContext({
        javaScriptEnabled: false,
        viewport: { width, height: 900 },
      });
      try {
        const page = await context.newPage();
        await page.goto(`${origin}/product.html`);
        await inspect(page, `product/no-js-${width}`);
        await inspectIntroduction(page);
        assert.equal(await page.locator("a[data-viewer]:visible").count(), 3);
        await page.locator('.product-contents a[href="#briefing"]').click();
        await page.waitForURL(`${origin}/product.html#briefing`);
        await page.locator(".ending .button").click();
        await page.waitForURL(`${origin}/#download`);
      } finally {
        await context.close();
      }
    }

    // macOS WebKit uses Option-Tab to include links in the focus order.
    const linkTabModifier =
      process.platform === "darwin" && browser.browserType().name() === "webkit"
        ? "Alt+"
        : "";
    for (const viewport of [
      { width: 960, height: 600 },
      { width: 568, height: 320 },
      { width: 390, height: 667 },
      { width: 320, height: 568 },
    ]) {
      const compact = await browser.newContext({
        viewport,
        reducedMotion: "reduce",
      });
      try {
        const page = await compact.newPage();
        await page.goto(`${origin}/product.html`);
        await inspect(
          page,
          `product/compact-${viewport.width}x${viewport.height}`,
        );
        await inspectIntroduction(page);
        for (const link of await page.locator(".product-contents a").all()) {
          await link.focus();
          await page.keyboard.press(`${linkTabModifier}Tab`);
          await page.keyboard.press(`${linkTabModifier}Shift+Tab`);
          assert.ok(
            await link.evaluate(
              (element) =>
                element === document.activeElement &&
                getComputedStyle(element).outlineStyle !== "none",
            ),
          );
        }
        await page
          .locator('.product-contents a[href="#delivery"]')
          .press("Enter");
        await page.waitForURL(`${origin}/product.html#delivery`);
        await page.locator(".product-example").screenshot({
          path: join(
            proofs,
            `product-example-${viewport.width}x${viewport.height}.png`,
          ),
        });
      } finally {
        await compact.close();
      }
    }

    const context = await browser.newContext({
      viewport: { width: 1440, height: 900 },
    });
    try {
      const page = await context.newPage();
      const errors = [];
      page.on("pageerror", (error) => errors.push(error.message));
      await page.goto(`${origin}/product.html`);
      await inspectIntroduction(page);
      await page.locator(".ending-art").scrollIntoViewIfNeeded();
      await page.waitForFunction(() =>
        document
          .querySelector(".ending")
          .getAnimations({ subtree: true })
          .some((a) => a.playState === "running"),
      );
      await page.emulateMedia({ reducedMotion: "reduce" });
      await page.waitForFunction(() => document.getAnimations().length === 0);
      await page.emulateMedia({ reducedMotion: "no-preference" });
      await page.locator(".product-intro").scrollIntoViewIfNeeded();
      await page.locator(".ending-art").scrollIntoViewIfNeeded();
      await page.waitForTimeout(200);
      assert.equal(
        await page.evaluate(
          () =>
            document.querySelector(".ending").getAnimations({ subtree: true })
              .length,
        ),
        0,
      );
      await page.reload();
      await page.waitForFunction(() =>
        document.querySelector(".ending-bend svg"),
      );
      await inspect(page, "product/reload");
      assert.deepEqual(errors, []);
    } finally {
      await context.close();
    }

    const fallback = await browser.newContext({
      viewport: { width: 390, height: 844 },
    });
    try {
      await fallback.addInitScript(() => {
        delete window.IntersectionObserver;
      });
      const page = await fallback.newPage();
      await page.goto(`${origin}/product.html`);
      await inspect(page, "product/no-observer");
      await inspectIntroduction(page);
      await page.locator('.product-contents a[href="#dashboard"]').click();
      await page.waitForURL(origin + "/product.html#dashboard");
      assert.equal(
        await page.evaluate(() => document.getAnimations().length),
        0,
      );
    } finally {
      await fallback.close();
    }
    console.log(
      "Product browser checks passed: introduction, navigation, examples, image viewer, motion, no-JS and observer fallback.",
    );
  });
}
