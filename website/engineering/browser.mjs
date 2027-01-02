import assert from "node:assert/strict";
import { engineeringIndex, engineeringPaths } from "./render.mjs";

async function compareDrafts(page, slug) {
  const states = {
    "checking-sources.html": [["ben"], ["no-estimate"], ["no-date"]],
    "personal-notes.html": [
      ["ben", "eli"],
      ["three", "eli-three"],
    ],
    "working-rules.html": [["plan"], ["later"]],
  }[slug];
  if (!states) return;
  const radios = page.getByRole("radio");
  assert.equal(await radios.count(), states.length);
  await radios.first().focus();
  for (const [index, names] of states.entries()) {
    if (index) await page.keyboard.press("ArrowRight");
    assert.ok(await radios.nth(index).isChecked());
    const option = page.locator("article [aria-live] .eng-option:visible");
    assert.equal(await option.count(), 1);
    const images = await option
      .locator("img")
      .evaluateAll((items) => items.map((item) => item.getAttribute("src")));
    assert.deepEqual(
      images,
      names.map((name) => `/media/engineering-radar/${name}.webp`),
    );
    if (slug === "working-rules.html") {
      const draft = await option.locator("blockquote").innerText();
      assert.match(draft, /checkout timeouts/);
      assert.equal(draft.includes("test retries"), index === 0);
    }
  }
}

async function checkWorkspace(page, origin, scripting) {
  await page.locator(".eng-try").press("Enter");
  await page.waitForURL(origin + engineeringIndex + "#workspace");
  const download = page.locator("#workspace a[download]");
  const [file] = await Promise.all([
    page.waitForEvent("download"),
    download.press("Enter"),
  ]);
  assert.equal(file.suggestedFilename(), "engineering-radar.zip");
  assert.equal(await file.failure(), null);
  await page.locator("#workspace summary").press("Space");
  const opener = page.locator("#workspace .eng-screen");
  assert.ok(await opener.isVisible());
  const src = origin + "/media/engineering-radar/setup.webp";
  await opener.press("Enter");
  if (!scripting) {
    await page.waitForURL(src);
    await page.goto(origin + engineeringIndex);
    return;
  }
  const viewer = page.getByRole("dialog");
  const image = viewer.locator("img");
  await image.evaluate((img) => img.decode());
  assert.equal(await image.getAttribute("src"), src);
  assert.equal(
    await image.getAttribute("alt"),
    await opener.locator("img").getAttribute("alt"),
  );
  await viewer.locator(".viewer-zoom").press("Enter");
  assert.ok(
    await image.evaluate((img) => img.clientWidth === img.naturalWidth),
  );
  await page.keyboard.press("Escape");
  await viewer.waitFor({ state: "hidden" });
  assert.ok(await opener.evaluate((link) => link.matches(":focus")));
}

async function checkVisible(link) {
  assert.ok(
    await link.evaluate((el) => {
      const rect = el.getClientRects()[0];
      const hit = el.ownerDocument.elementFromPoint(
        rect.x + rect.width / 2,
        rect.y + rect.height / 2,
      );
      return el.contains(hit);
    }),
    "The link is in the viewport and unobstructed",
  );
}

async function checkMenuFallback(page, linkKey) {
  for (const selector of [".mobile-menu", ".eng-picker"]) {
    const menu = page.locator(selector);
    await page.locator("html").evaluate((root) => root.scrollTo(0, 2500));
    const trigger = menu.locator("summary");
    await trigger.click();
    await checkVisible(menu.locator("a").first());
    await menu.locator("a").last().focus();
    await page.keyboard.press(linkKey);
    await checkVisible(page.locator(":focus"));
    await trigger.press("Enter");
  }
}

async function checkTopicMenu(browser, origin, linkKey) {
  const page = await browser.newPage({
    viewport: { width: 390, height: 844 },
    reducedMotion: "reduce",
  });
  try {
    await page.goto(origin);
    await page.locator(".mobile-menu summary").press("Enter");
    await page
      .locator(`.mobile-menu a[href="${engineeringIndex}"]`)
      .press("Enter");
    await page.waitForURL(origin + engineeringIndex);
    await page.locator('.eng-actions a[href="#workday"]').press("Enter");
    await page.waitForURL(origin + engineeringIndex + "#workday");
    const nav = page.locator(".eng-nav");
    const toggle = nav.locator("summary");
    const panel = nav.locator(".eng-list");
    const box = await nav.boundingBox();
    assert.ok(box.y >= 0);
    assert.ok(
      box.y + box.height <= (await page.locator("#workday").boundingBox()).y,
    );
    await toggle.press("Enter");
    await page.keyboard.press(linkKey);
    assert.equal(
      await page.locator(":focus").getAttribute("href"),
      engineeringPaths[1],
    );
    await page.keyboard.press("Escape");
    assert.ok(await panel.isHidden());
    assert.ok(await toggle.evaluate((el) => el.matches(":focus")));
    await toggle.press("Space");
    await page.mouse.click(4, 4);
    assert.ok(await panel.isHidden());

    await page.setViewportSize({ width: 920, height: 320 });
    await page.goto(origin + engineeringIndex);
    await toggle.press("Enter");
    const lowerEdge = await panel.evaluate((list) => {
      list.scrollTop = list.scrollHeight;
      return Math.max(
        ...[...list.querySelectorAll("a")].map(
          (link) => link.getBoundingClientRect().bottom,
        ),
      );
    });
    assert.ok(lowerEdge <= page.viewportSize().height);

    const href = engineeringPaths.at(-1);
    await panel.locator(`a[href="${href}"]`).focus();
    await page.setViewportSize({ width: 1152, height: 500 });
    await nav.locator(`.eng-desktop a[href="${href}"]:focus`).waitFor();
    await checkVisible(page.locator(":focus"));
    await page.setViewportSize({ width: 390, height: 844 });
    await nav.locator("summary:focus").waitFor();
    assert.ok(await panel.isHidden());
  } finally {
    await page.close();
  }
}

export async function checkEngineering(browser, origin, inspect) {
  const linkKey =
    process.platform === "darwin" && browser.browserType().name() === "webkit"
      ? "Alt+Tab"
      : "Tab";
  await checkTopicMenu(browser, origin, linkKey);
  for (const width of [320, 1280]) {
    const page = await browser.newPage({
      viewport: { width, height: 800 },
      javaScriptEnabled: width > 320,
      reducedMotion: "reduce",
    });
    try {
      await page.goto(origin);
      await page.locator(".engineering-link").press("Enter");
      await page.waitForURL(origin + engineeringIndex);
      await inspect(page, `engineering/${width}`);
      assert.equal(await page.locator("#workday a").count(), 12);
      const diagram = page.locator(".eng-flow");
      for (const name of ["Slack", "GitHub", "Jira"]) {
        const link = diagram.getByRole("link", { name, exact: true });
        const mark = link.getByRole("img", { name, exact: true });
        assert.equal(
          await mark.getAttribute("src"),
          `/media/services/${name.toLowerCase()}.svg`,
        );
        await mark.evaluate((img) => img.decode());
        assert.ok(await mark.isVisible());
      }
      if (width === 320) await checkMenuFallback(page, linkKey);
      await checkWorkspace(page, origin, width > 320);
      const nav = page.locator(".eng-nav");
      const summary = nav.locator("summary");
      const links = nav.locator(".eng-desktop a:visible, .eng-list a:visible");
      const paths = engineeringPaths.slice(1);
      const compact = width === 320;
      assert.equal(await summary.isVisible(), compact);
      if (compact) assert.equal(await links.count(), 0);
      else {
        const rail = await nav.boundingBox();
        assert.ok(rail.y >= 0);
        assert.ok(
          rail.x + rail.width <= (await page.locator("main").boundingBox()).x,
        );
      }
      for (const path of paths) {
        if (compact) await summary.press("Enter");
        assert.deepEqual(
          await links.evaluateAll((items) => items.map((a) => a.pathname)),
          paths,
        );
        await nav.locator(`a[href="${path}"]:visible`).press("Enter");
        await page.waitForURL(origin + path);
        assert.equal(
          await page
            .locator(`.desktop-nav a[href="${engineeringIndex}"]`)
            .getAttribute("aria-current"),
          "location",
        );
        assert.equal(
          await nav
            .locator(
              compact
                ? ".eng-list [aria-current=page]"
                : ".eng-desktop [aria-current=page]",
            )
            .getAttribute("href"),
          path,
        );
        const slug = path.slice(engineeringIndex.length);
        await inspect(page, `${slug}/${width}`);
        for (const toggle of await page
          .locator("article details summary")
          .all()) {
          await toggle.press("Space");
        }
        await compareDrafts(page, slug);
        await page.locator("html").evaluate((root) => {
          root.style.fontSize = "200%";
        });
        await inspect(page, `${slug}/${width}/large`);
      }
      await page.locator(".eng-home").press("Enter");
      await page.waitForURL(origin + engineeringIndex);
    } finally {
      await page.close();
    }
  }
}
