import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { test } from "node:test";

async function checkTextReflow(page, width) {
  for (const scale of [150, 200]) {
    const overflow = await page.evaluate((percent) => {
      const root = document.documentElement;
      root.style.fontSize = percent + "%";
      const boxes = document.querySelectorAll(
        ".principles-nav a, .principles-ai-option, .principles-note, .principle-links",
      );
      return [root, ...boxes]
        .filter((box) => box.scrollWidth > box.clientWidth + 1)
        .map((box) => box.className || box.tagName);
    }, scale);
    assert.deepEqual(overflow, [], `Principles at ${width}px, ${scale}% text`);
  }
}

export function checkPrinciples(browser, origin, inspect) {
  return test("Principles page and example note", async () => {
    for (const width of [1280, 820, 768, 390, 320]) {
      const context = await browser.newContext({
        viewport: { width, height: 850 },
        javaScriptEnabled: width !== 320,
        reducedMotion: "reduce",
      });
      try {
        const page = await context.newPage();
        if (width === 1280) {
          await page.goto(origin);
          await page.locator(".overview-link").click();
          await page.waitForURL(`${origin}/principles.html`);
        } else {
          await page.goto(`${origin}/principles.html`);
        }
        await inspect(page, `principles/${width}`);
        assert.equal(
          await page.getByRole("heading", { level: 1 }).innerText(),
          "Where does your work go?",
        );
        assert.equal(
          await page.locator(".site-footer [aria-current=page]").innerText(),
          "Principles",
        );
        assert.equal(
          await page.locator(".page-progress, [data-motion-scene]").count(),
          0,
        );
        const layout = await page.evaluate(() => {
          const rect = (selector) =>
            document.querySelector(selector).getBoundingClientRect();
          const art = rect(".principles-art");
          const heading = rect(".principles-heading");
          const contents = rect(".principles-nav");
          return {
            artAlongside:
              art.left > heading.right && art.bottom <= contents.top,
            artAfter: art.top > contents.bottom,
            claimsAboveFold: contents.bottom <= innerHeight,
          };
        });
        assert.ok(layout.claimsAboveFold);
        assert.ok(width > 768 ? layout.artAlongside : layout.artAfter);
        const chapterLinks = page.locator(".principles-nav a");
        assert.deepEqual(
          await chapterLinks.evaluateAll((links) =>
            links.map((link) => link.hash),
          ),
          [
            "#your-files",
            "#data-access",
            "#make-it-yours",
            "#open-development",
          ],
        );

        assert.equal(
          await page.locator("#make-it-yours a").getAttribute("href"),
          "/guides/understand-connections-and-sources.html",
        );
        const sync = page.locator("#sync");
        assert.match(await sync.innerText(), /not on Windows/);
        assert.match(
          await sync.innerText(),
          /doesn’t cover requests to your AI provider/,
        );
        const note = page.getByRole("link", { name: "Download Markdown" });
        await page.keyboard.press("Tab");
        assert.equal(
          await page.locator(":focus").getAttribute("href"),
          "#main",
        );
        await page.keyboard.press("Enter");
        assert.equal(await page.locator(":focus").getAttribute("id"), "main");
        await page.keyboard.press("Tab");
        assert.equal(
          await page.locator(":focus").getAttribute("href"),
          "#your-files",
        );
        await page.keyboard.press("Enter");
        await page.waitForURL(`${origin}/principles.html#your-files`);
        assert.equal(
          await page.locator(":focus").getAttribute("id"),
          "your-files",
        );
        assert.ok(
          await page
            .locator("#your-files h2")
            .evaluate(
              (heading) =>
                heading.getBoundingClientRect().top >=
                document.querySelector(".header").getBoundingClientRect()
                  .bottom,
            ),
        );
        await page.keyboard.press("Tab");
        assert.equal(
          await page.locator(":focus").getAttribute("download"),
          "weekend-plans.md",
        );

        const [download] = await Promise.all([
          page.waitForEvent("download"),
          page.keyboard.press("Enter"),
        ]);
        assert.ok(await note.isVisible());
        assert.equal(
          download.suggestedFilename(),
          await page.locator(".principles-note figcaption code").innerText(),
        );
        assert.equal(
          await readFile(await download.path(), "utf8"),
          (await page.locator(".principles-note pre").textContent()) + "\n",
        );
        await checkTextReflow(page, width);
        await page.goto(origin);
        await page
          .locator('.hero-choices a[href$="#open-development"]')
          .press("Enter");
        await page.waitForURL(origin + "/principles.html#open-development");
        const source = page.locator("#open-development");
        assert.match(
          await source.locator("blockquote").innerText(),
          /what can it send to my AI provider/,
        );
        assert.equal(
          await source
            .getByRole("link", { name: "Source code" })
            .getAttribute("href"),
          "https://github.com/getsituate/situate",
        );
        await page.goto(origin);
        await page
          .locator('.hero-choices a[href$="#data-access"]')
          .press("Enter");
        await page.waitForURL(origin + "/principles.html#data-access");
        await page.locator('#data-access a[href="#sync"]').press("Enter");
        await page.waitForURL(origin + "/principles.html#sync");
        assert.ok(
          await sync.evaluate(
            (element) =>
              element.getBoundingClientRect().top >=
              document.querySelector(".header").getBoundingClientRect().bottom,
          ),
        );
        await sync.locator("a").press("Enter");
        await page.waitForURL(origin + "/privacy.html#synchronization");
      } finally {
        await context.close();
      }
    }
  });
}
