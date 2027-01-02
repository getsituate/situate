import assert from "node:assert/strict";
import { once } from "node:events";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { build, createBuildServer, createPreviewServer } from "../site.mjs";
import { engineeringPaths } from "../engineering/render.mjs";
import blog from "../blog/catalog.en.json" with { type: "json" };

const article = "/guides/create-a-workspace.html";
const heading = "Set up your first workspace";

async function listen(t, server) {
  server.listen(0, "127.0.0.1");
  t.after(
    () =>
      new Promise((resolve) => {
        server.close(resolve);
        server.closeAllConnections();
      }),
  );
  await once(server, "listening");
  return `http://127.0.0.1:${server.address().port}`;
}

async function builtSite(t) {
  const directory = await mkdtemp(join(tmpdir(), "situate-guide-build-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  await mkdir(join(directory, "guides"));
  await writeFile(join(directory, "guides/old-guide.html"), "Old guide");
  await build(directory, { analyticsToken: "" });
  return listen(t, createBuildServer(directory));
}

await test("the default website build and source preview expose the same workspace guide", async (t) => {
  const built = await builtSite(t);
  const preview = await listen(t, createPreviewServer());
  for (const origin of [built, preview]) {
    const home = await fetch(origin).then((response) => response.text());
    assert.match(home, /href="\/guides\/">Guides<\/a>/);
    const index = await fetch(`${origin}/guides/`);
    assert.equal(index.status, 200);
    assert.equal(index.headers.get("x-robots-tag"), "noindex, nofollow");
    const contents = await index.text();
    assert.match(contents, /href="\/guides\/create-a-workspace.html"/);
    assert.doesNotMatch(contents, /synchronize-a-workspace/);
    const page = await fetch(origin + article);
    assert.equal(page.status, 200);
    const html = await page.text();
    assert.match(html, /href="\/guides\/callouts.css"/);
    const callouts = await fetch(`${origin}/guides/callouts.css`);
    assert.equal(callouts.status, 200);
    assert.match(callouts.headers.get("content-type"), /text\/css/);
    assert.match(await callouts.text(), /\.guide-callout-label/);
    assert.match(
      html,
      /<h1 id="guide-title">Set up your first workspace<\/h1>/,
    );
    assert.match(
      html,
      /rel="canonical" href="https:\/\/getsituate\.com\/guides\/create-a-workspace.html"/,
    );
    assert.match(
      html,
      /<h2 id="connect-ai">Connect an AI provider and check your model<\/h2>/,
    );
    const sitemap = await fetch(`${origin}/guides/sitemap.xml`);
    assert.match(sitemap.headers.get("content-type"), /application\/xml/);
    const urls = await sitemap.text();
    assert.doesNotMatch(urls, /synchronize-a-workspace/);
    assert.match(
      urls,
      /<loc>https:\/\/getsituate\.com\/guides\/create-a-workspace.html<\/loc>/,
    );
    for (const path of [
      "/guides/synchronize-a-workspace.html",
      "/guides/assets/sync-overview-en.webp",
      "/guides/old-guide.html",
      "/guides/find-missing-images.html",
      "/guides/create-a-workspace.adoc",
    ]) {
      assert.equal((await fetch(origin + path)).status, 404, path);
    }
  }
  assert.equal(
    await fetch(built + article).then((response) => response.text()),
    await fetch(preview + article).then((response) => response.text()),
  );
});

await test("the weekly review offers the same sample notes in preview and build", async (t) => {
  const built = await builtSite(t);
  const preview = await listen(t, createPreviewServer());
  const path = "/guides/build-a-weekly-review.html";
  const html = await fetch(built + path).then((response) => response.text());
  assert.equal(
    html,
    await fetch(preview + path).then((response) => response.text()),
  );
  assert.match(html, /href="#sample-notes"/);
  assert.match(
    html,
    /<h2 id="sample-notes">Try a review with sample notes<\/h2>/,
  );
  assert.match(html, /What have I promised, and whose reply am I waiting for/);
  for (const name of ["Website", "Workshop"]) {
    const file = "/examples/" + name.toLowerCase() + ".txt";
    assert.ok(html.includes(`href="${file}" download="${name}.md"`));
  }
});

await test("the root sitemap lists every public page at its canonical URL", async (t) => {
  const origin = await builtSite(t);
  const urls = async (path) => {
    const response = await fetch(origin + path);
    assert.equal(response.status, 200);
    assert.match(response.headers.get("content-type"), /^application\/xml/);
    const xml = await response.text();
    assert.match(
      xml,
      /<urlset xmlns="http:\/\/www\.sitemaps\.org\/schemas\/sitemap\/0\.9">/,
    );
    return Array.from(
      xml.matchAll(/<loc>([^<]+)<\/loc>/g),
      (match) => match[1],
    );
  };
  const expected = [
    ...[
      "/",
      "/principles.html",
      "/privacy.html",
      "/legal-notice.html",
      ...engineeringPaths,
      "/blog/",
      ...blog.posts.flatMap(({ slug, author }) => [
        `/blog/${slug}.html`,
        `/blog/authors/${author}.html`,
      ]),
    ].map((path) => `https://getsituate.com${path}`),
    ...(await urls("/guides/sitemap.xml")),
  ];
  const listed = await urls("/sitemap.xml");
  assert.deepEqual(new Set(listed), new Set(expected));
  assert.equal(new Set(listed).size, listed.length);
  const titles = new Set();
  const descriptions = new Set();
  for (const url of listed) {
    const response = await fetch(origin + new URL(url).pathname, {
      redirect: "error",
    });
    assert.equal(response.status, 200, url);
    const html = await response.text();
    assert.doesNotMatch(html, /href="\/product\.html/, url);
    assert.ok(html.includes(`rel="canonical" href="${url}"`), url);
    assert.ok(html.includes(`data-page-path="${new URL(url).pathname}"`), url);
    const title = html.match(/<title>([^<]+)<\/title>/)?.[1].trim();
    const description = html
      .match(/<meta name="description" content="([^"]+)"/)?.[1]
      .trim();
    assert.ok(title && !titles.has(title), `Missing or repeated title: ${url}`);
    assert.ok(
      description && !descriptions.has(description),
      `Missing or repeated description: ${url}`,
    );
    titles.add(title);
    descriptions.add(description);
    assert.doesNotMatch(html, /<meta\b[^>]*\bnoindex\b/i, url);
  }
});

await test("task guides describe the example before the first step", async (t) => {
  const origin = await builtSite(t);
  const plugin = await fetch(
    origin + "/guides/build-your-first-plugin.html",
  ).then((response) => response.text());
  assert.match(
    plugin,
    /<title>Build a plugin to see open tasks across your notes \| Situate<\/title>/,
  );
  assert.match(plugin, /<h1 id="guide-title">Build your first plugin<\/h1>/);
  const email = await fetch(origin + "/guides/turn-email-into-tasks.html").then(
    (response) => response.text(),
  );
  const description = email.match(
    /<meta name="description" content="([^"]+)"/,
  )[1];
  assert.match(description, /without connecting your inbox/);
  assert.ok(email.includes(`<p>${description}</p>`));
});

await test("provider guides have separate pages and link back to model selection", async (t) => {
  const origin = await builtSite(t);
  const overview = await fetch(`${origin}/guides/connect-an-ai-provider.html`);
  assert.equal(overview.status, 200);
  const overviewHtml = await overview.text();
  assert.match(overviewHtml, /id="recommended-models"/);
  const sitemap = await fetch(`${origin}/guides/sitemap.xml`);
  const sitemapXml = await sitemap.text();

  for (const [id, provider] of [
    ["connect-openai", "OpenAI"],
    ["connect-anthropic", "Anthropic"],
    ["connect-openrouter", "OpenRouter"],
    ["connect-openai-compatible-server", "an OpenAI-compatible server"],
  ]) {
    const path = `/guides/${id}.html`;
    const canonical = `https://getsituate.com${path}`;
    const page = await fetch(origin + path);
    assert.equal(page.status, 200);
    const html = await page.text();
    assert.ok(overviewHtml.includes(`href="${id}.html"`));
    assert.ok(
      html.includes(`<h1 id="guide-title">Connect ${provider} to Situate</h1>`),
    );
    assert.ok(html.includes(`rel="canonical" href="${canonical}"`));
    assert.ok(
      html.includes('href="connect-an-ai-provider.html#check-your-model"'),
    );
    assert.ok(sitemapXml.includes(`<loc>${canonical}</loc>`));
    if (id === "connect-anthropic")
      assert.match(
        html,
        /<a href="https:\/\/www\.anthropic\.com\/legal\/consumer-terms">Anthropic’s Consumer Terms of Service<\/a>/,
      );
  }
});

await test(
  "the built guide keeps its navigation and readable steps at wide and narrow sizes",
  { skip: !process.env.GUIDE_BROWSER },
  async (t) => {
    const { chromium } =
      await import("../../client/node_modules/playwright/index.mjs");
    const origin = await builtSite(t);
    const browser = await chromium.launch();
    t.after(() => browser.close());
    for (const width of [320, 1440]) {
      const page = await browser.newPage({ viewport: { width, height: 900 } });
      try {
        await page.goto(`${origin}/guides/`);
        const entry = page.locator(".guide-featured-lead");
        assert.equal(await entry.getAttribute("href"), article);
        await entry.locator("img").evaluate((image) => image.decode());
        await entry.click();
        await page
          .getByRole("heading", { name: heading, exact: true })
          .waitFor();
        const topics = page.getByRole("navigation", { name: "Topics" });
        if (width === 320)
          await topics.getByRole("button", { name: "All topics" }).click();
        assert.equal(
          await topics
            .getByRole("link", { name: heading })
            .getAttribute("aria-current"),
          "page",
        );
        await page
          .getByRole("link", {
            name: "Connect an AI provider and check your model",
          })
          .click();
        await page.waitForURL(`${origin}${article}#connect-ai`);
        assert.ok(
          await page
            .getByRole("heading", {
              name: "Connect an AI provider and check your model",
            })
            .isVisible(),
        );
        assert.ok(
          await page
            .locator("html")
            .evaluate((root) => root.scrollWidth <= root.clientWidth),
        );
        await topics.getByRole("link", { name: "Guides", exact: true }).click();
        await page.waitForURL(`${origin}/guides/`);
        assert.ok(await entry.isVisible());
        await entry.click();
        await page
          .getByRole("link", {
            name: "research and save findings in chat",
            exact: true,
          })
          .click();
        await page
          .getByRole("heading", {
            name: "Research and save your findings in chat",
            level: 1,
          })
          .waitFor();
        const example = page.locator(".guide-input").first();
        const sample = example.locator("pre");
        assert.ok(
          await example
            .getByText("Example message", { exact: true })
            .isVisible(),
        );
        await sample.selectText();
        assert.equal(
          await page.evaluate(() => globalThis.getSelection()?.toString()),
          "My balcony gets direct sun most of the afternoon. I have a deep planter and want to grow two herbs for cooking. Save this in a note called Plan the balcony.",
        );
        assert.ok(
          await sample.evaluate((element) => {
            const style = globalThis.getComputedStyle(element);
            const prose = element.closest(".guide-prose");
            return (
              style.whiteSpace === "pre-wrap" &&
              style.fontFamily ===
                globalThis.getComputedStyle(prose).fontFamily &&
              element.scrollWidth <= element.clientWidth
            );
          }),
        );
        await page.evaluate(() => globalThis.getSelection()?.removeAllRanges());
        await page
          .getByRole("link", { name: "add it to your working method" })
          .click();
        await page
          .getByRole("heading", {
            name: "Change your working method",
            level: 1,
          })
          .waitFor();
        assert.ok(
          await page
            .locator("html")
            .evaluate((root) => root.scrollWidth <= root.clientWidth),
        );
        await page.goto(
          `${origin}/guides/connect-an-ai-provider.html#recommended-models`,
        );
        const tip = page.locator(".admonitionblock.tip").filter({
          hasText: "Choose Recommended when it’s available.",
        });
        const label = tip.getByText("Tip", { exact: true });
        assert.ok(await label.isVisible());
        assert.ok(
          await tip.evaluate(
            (element) =>
              globalThis.getComputedStyle(element).borderInlineStartWidth ===
                "0px" && element.scrollWidth <= element.clientWidth,
          ),
        );
        const labelBounds = await label.boundingBox();
        const adviceBounds = await tip
          .locator(".guide-callout-body")
          .boundingBox();
        assert.ok(labelBounds && adviceBounds);
        if (width === 320) {
          assert.equal(adviceBounds.x, labelBounds.x);
          assert.ok(adviceBounds.y > labelBounds.y);
        } else {
          assert.ok(adviceBounds.x > labelBounds.x + labelBounds.width);
        }
      } finally {
        await page.close();
      }
    }
  },
);
