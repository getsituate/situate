import assert from "node:assert/strict";
import { once } from "node:events";
import { readdirSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { createBuildServer } from "../site.mjs";
import { siteOrigin } from "../sitemap.mjs";
import { renderBlog } from "../blog/render.mjs";
import shared from "../messages.en.json" with { type: "json" };
import {
  windowsDownloadPath,
  windowsDownloadsFor,
} from "../download-fixtures.mjs";

const { test, expect } = createRequire(
  new URL("../../client/package.json", import.meta.url),
)("@playwright/test");
const build = process.env.WEBSITE_BUILD;
const macInstaller = `${siteOrigin}/releases/2.4.6/Situate.dmg`;
const routes = readdirSync(build, { recursive: true, withFileTypes: true })
  .filter((entry) => entry.isFile() && entry.name.endsWith(".html"))
  .map((entry) => join(entry.parentPath.slice(build.length), entry.name))
  .map((path) => "/" + path.replace(/^\//, ""))
  .sort();
const references = routes.map((path) =>
  path
    .slice(1)
    .split("/")
    .map((part) =>
      part.replace(/[^a-zA-Z0-9-]/g, (char) =>
        char === "." ? "-" : "-u" + char.codePointAt(0).toString(16) + "-",
      ),
    ),
);
assert.equal(
  new Set(references.map((parts) => parts.join("/"))).size,
  routes.length,
  "Website routes collide in the snapshot names",
);
assert(routes.includes("/index.html"), "Missing built home page");
let server;
let origin;
test.beforeAll(async () => {
  server = createBuildServer(build);
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  origin = `http://127.0.0.1:${server.address().port}`;
});
test.afterAll(
  () =>
    new Promise((done) => {
      server.close(done);
      server.closeAllConnections();
    }),
);

for (const [index, file] of routes.entries()) {
  const path = file === "/index.html" ? "/" : file;
  test(`full page: ${path}`, async ({ page, context }) => {
    const broken = new Set();
    await context.route("**/*", (route) => {
      const url = new URL(route.request().url());
      if (url.origin !== origin) {
        broken.add(url.href);
        return route.abort();
      }
      if (url.pathname === "/releases/current/download.json")
        return route.fulfill({
          json: {
            version: "2.4.6",
            url: macInstaller,
            sha256: "12".repeat(32),
            size: 12345678,
            minimumSystemVersion: "12.0",
            architecture: "universal",
            distribution: "direct",
          },
        });
      if (url.pathname === windowsDownloadPath)
        return route.fulfill({ json: windowsDownloadsFor() });
      return route.continue();
    });
    page.on("response", (response) => {
      if (!response.ok()) broken.add(response.url());
    });
    expect((await page.goto(origin + path)).ok()).toBe(true);
    await expect(page.locator("h1")).toBeVisible();
    if (path === "/") {
      await expect(
        page.locator('#download a[href$="/Situate.dmg"]'),
      ).toBeAttached();
      await expect(
        page.getByRole("button", { name: "Download x64" }),
      ).toBeEnabled();
      await expect(
        page.getByRole("button", { name: "Download ARM64" }),
      ).toBeEnabled();
    }
    const links = await page.evaluate(async () => {
      await document.fonts.ready;
      const images = [...document.images].filter((img) =>
        img.hasAttribute("src"),
      );
      for (const img of images) img.loading = "eager";
      await Promise.all(images.map((img) => img.decode()));
      return [...document.querySelectorAll("a[href]")].map((link) => link.href);
    });
    for (const link of new Set(links)) {
      const url = new URL(link);
      if (url.origin !== origin && url.origin !== siteOrigin) continue;
      if (path === "/" && link === macInstaller) continue;
      if (url.hash && url.pathname === path) {
        const id = decodeURIComponent(url.hash.slice(1));
        expect(
          await page.evaluate(
            (target) =>
              !!(
                document.getElementById(target) ||
                document.getElementsByName(target).length
              ),
            id,
          ),
          link,
        ).toBe(true);
        continue;
      }
      const response = await context.request.get(
        origin + url.pathname + url.search,
      );
      expect(response.ok(), link).toBe(true);
      if (
        url.hash &&
        response.headers()["content-type"]?.startsWith("text/html")
      ) {
        const html = await response.text();
        expect(
          await page.evaluate(
            ({ html, id }) => {
              const doc = new DOMParser().parseFromString(html, "text/html");
              return !!(
                doc.getElementById(id) || doc.getElementsByName(id).length
              );
            },
            { html, id: decodeURIComponent(url.hash.slice(1)) },
          ),
          link,
        ).toBe(true);
      }
      await response.dispose();
    }
    expect([...broken]).toEqual([]);
    if (path.startsWith("/blog/")) {
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(page.viewportSize().width);
      await test.info().attach(`${path}.png`, {
        body: await page.screenshot({ fullPage: true }),
        contentType: "image/png",
      });
      return;
    }
    await expect(page).toHaveScreenshot(
      [...references[index].slice(0, -1), references[index].at(-1) + ".png"],
      {
        fullPage: true,
        timeout: 15_000,
      },
    );
  });
}

const { files: blog } = renderBlog(
  {
    authors: {
      alex: {
        name: "Alex Lane",
        bio: "Alex writes about keeping track of projects and conversations.",
      },
    },
    posts: [
      {
        slug: "follow-up",
        title: "Where Did I Leave That Conversation?",
        description:
          "My notes said to call on Friday. The reason was three replies further down the thread.",
        date: "2026-03-03",
        author: "alex",
        cover: "email-clipping.jpg",
        coverAlt: "Scissors cut a message from an email thread.",
        body: `<p>On Friday morning my calendar reminded me to call the printer. The note just said <em>check the proof</em>.</p>
      <p>Which proof? I had sent two files on Monday.</p>
      <h2>One more line</h2>
      <p>Now I keep a <a href="/guides/">link</a> to the message that prompted the call. It saves me a trip through my inbox.</p>`,
      },
      {
        slug: "notes",
        title: "Notes on the Way Home",
        description: "I record a voice note before I forget what we decided.",
        date: "2026-03-02",
        author: "alex",
        cover: "dictated-notes.jpg",
        coverAlt: "A microphone next to a folder.",
        body: "<p>I start with the decision.</p>",
      },
      {
        slug: "friday",
        title: "A Short List for Friday",
        description: "Which open questions can wait until next week?",
        date: "2026-03-01",
        author: "alex",
        cover: "september-email.jpg",
        coverAlt: "A telephone cord underlines a date in an email.",
        body: "<p>I write down what can wait.</p>",
      },
    ],
  },
  shared,
);

for (const [name, file] of [
  ["index", "blog/index.html"],
  ["article", "blog/follow-up.html"],
  ["author", "blog/authors/alex.html"],
]) {
  test(`blog layout: ${name}`, async ({ page }) => {
    const url = `${origin}/${file}`;
    await page.route(url, (route) =>
      route.fulfill({ contentType: "text/html", body: blog.get(file) }),
    );
    await page.goto(url);
    await expect(page.locator("h1")).toBeVisible();
    await expect(page).toHaveScreenshot(["blog", `${name}.png`], {
      fullPage: true,
    });
  });
}

test("Windows installer confirmation", async ({ page }) => {
  await page.route(`**${windowsDownloadPath}`, (route) =>
    route.fulfill({ json: windowsDownloadsFor() }),
  );
  await page.route("**/releases/current/download.json", (route) =>
    route.fulfill({ status: 404 }),
  );
  await page.goto(`${origin}/#download`);
  await page.getByRole("button", { name: "Download x64" }).click();
  const dialog = page.getByRole("dialog", {
    name: "Download for Windows (x64)",
  });
  await expect(dialog).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Cancel" })).toBeFocused();
  await expect(dialog).toHaveScreenshot("windows-installer.png");
});
