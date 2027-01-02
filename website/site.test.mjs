import test from "node:test";
import assert from "node:assert/strict";
import {
  mkdtemp,
  readFile,
  readdir,
  rm,
  mkdir,
  writeFile,
  link,
  symlink,
  copyFile,
  realpath,
  chmod,
} from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { once } from "node:events";
import { createHash } from "node:crypto";
import {
  analyticsConfiguration,
  websiteAnalyticsToken,
  createPreviewServer,
  createBuildServer,
  landingContentSecurityPolicy,
  legalContent,
  readBlog,
  render,
  build,
} from "./site.mjs";
import { spawn, spawnSync } from "node:child_process";
import {
  escapeHtml,
  renderHeader,
  renderFooter,
  legalLinks,
  menuLinks,
} from "./components.mjs";
import { renderLegalPage } from "./legal/render.mjs";
import { engineeringIndex, engineeringPaths } from "./engineering/render.mjs";
import { renderBlog } from "./blog/render.mjs";
import { parsePost } from "./blog/posts.mjs";

const blog = await readBlog();

async function copyWebsiteBuilder(directory) {
  for (const file of [
    "site.mjs",
    "hero.mjs",
    "meeting-demo.mjs",
    "today.mjs",
    "hiking-dashboard.mjs",
    "../client/packages/ui/src/icons.ts",
    "components.mjs",
    "sitemap.mjs",
    "legal/render.mjs",
    "engineering/render.mjs",
    "blog/render.mjs",
    "blog/posts.mjs",
    "blog/messages.en.json",
    "guides/render.mjs",
    "guides/messages.en.json",
    "messages.en.json",
  ]) {
    const target = join(directory, "website", file);
    await mkdir(dirname(target), { recursive: true });
    await copyFile(new URL(`./${file}`, import.meta.url), target);
  }
  const scripts = join(directory, "client/scripts");
  await mkdir(scripts, { recursive: true });
  await writeFile(
    join(scripts, "user-guide.mjs"),
    "export function compileUserGuide() { return { articles: [], chapters: [], featured: [], assets: new Map() }; }",
  );
}

test("analytics configuration exports only a public project token and defaults to disabled", async (t) => {
  assert.match(analyticsConfiguration(""), /"token":""/);
  const token = "phc_websiteSyntheticProjectToken12345";
  assert.equal(
    analyticsConfiguration(token),
    `window.situateAnalyticsConfig = Object.freeze(${JSON.stringify({ token })});\n`,
  );
  for (const value of [
    "phx_personalKey",
    "<script>",
    "phc_bad",
    "secret value",
  ])
    assert.throws(
      () => analyticsConfiguration(value),
      /public PostHog project token/,
    );
  const destination = await mkdtemp(join(tmpdir(), "situate-analytics-build-"));
  t.after(() => rm(destination, { recursive: true, force: true }));
  await build(destination, { analyticsToken: token });
  assert.equal(
    await readFile(join(destination, "analytics-config.js"), "utf8"),
    analyticsConfiguration(token),
  );
  for (const [file, hash] of [
    [
      "posthog-1.447.4.min.js",
      "a35c138863f5b54ce2e5fdfcf03800c564014a42d2d4abdee33930d30b1b1fbd",
    ],
    [
      "posthog-LICENSE.txt",
      "d3fb92ac01f0bef4078f89aac9f20f76da3383ad45becf6204abdf5495f43f8f",
    ],
    [
      "posthog-web-vitals-1.447.4.min.js",
      "3c6ab8a4e21f4d7c63d523109e480930845952e816dd27d4a0bbf215865f107e",
    ],
    [
      "web-vitals-LICENSE.txt",
      "bfdeded4040e05da31ca9b6239dc83bd23fa26ac8db87342a7ca4363f68916ff",
    ],
  ])
    assert.equal(
      createHash("sha256")
        .update(await readFile(join(destination, "vendor", file)))
        .digest("hex"),
      hash,
    );
  await assert.rejects(readFile(join(destination, "vendor/README.md")), {
    code: "ENOENT",
  });
});

test("website token configuration reads only private dotenv data with environment precedence", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "situate-website-env-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const options = { directory, environment: {} };
  assert.equal(await websiteAnalyticsToken(options), "");
  const token = "phc_websiteSyntheticProjectToken12345";
  await writeFile(
    join(directory, ".env"),
    `SITUATE_POSTHOG_TOKEN="${token}"\nPOSTHOG_CLI_API_KEY=private-api-value\nUNRELATED="$(touch should-not-exist)"\n`,
    { mode: 0o600 },
  );
  assert.equal(await websiteAnalyticsToken(options), token);
  assert.equal(
    await websiteAnalyticsToken({
      directory,
      environment: { SITUATE_POSTHOG_TOKEN: "" },
    }),
    "",
  );
  assert.equal(
    await websiteAnalyticsToken({
      directory,
      environment: { SITUATE_POSTHOG_TOKEN: "explicit" },
    }),
    "explicit",
  );
  assert.equal(
    await websiteAnalyticsToken({ directory, environment: { CI: "true" } }),
    "",
  );
  assert.equal(
    await websiteAnalyticsToken({
      directory,
      environment: { CI: "true", SITUATE_POSTHOG_TOKEN: token },
    }),
    token,
  );
  assert.deepEqual(await readdir(directory), [".env"]);
  assert.doesNotMatch(
    analyticsConfiguration(await websiteAnalyticsToken(options)),
    /private-api-value|POSTHOG_CLI|UNRELATED/,
  );
  await chmod(join(directory, ".env"), 0o644);
  await assert.rejects(websiteAnalyticsToken(options), /owner-only/);
  await chmod(join(directory, ".env"), 0o600);
  await writeFile(
    join(directory, "private.env"),
    "SITUATE_POSTHOG_TOKEN=" + token,
    { mode: 0o600 },
  );
  await rm(join(directory, ".env"));
  await symlink(join(directory, "private.env"), join(directory, ".env"));
  await assert.rejects(websiteAnalyticsToken(options), /regular/);
});

test("templates escape catalog values and reject missing translations", () => {
  assert.equal(
    render("<h1>{{title}}</h1>", { title: "<script>\"&'" }),
    "<h1>&lt;script&gt;&quot;&amp;&#39;</h1>",
  );
  assert.throws(() => render("{{missing}}", {}), /Missing translation/);
});

test("preview serves the landing page at the root and only public assets", async (t) => {
  const server = createPreviewServer();
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(
    () =>
      new Promise((done) => {
        server.close(done);
      }),
  );
  const origin = `http://127.0.0.1:${server.address().port}`;
  {
    const route = "/";
    const response = await fetch(origin + route);
    assert.equal(response.status, 200, route);
    const body = await response.text();
    assert.ok(body.includes('<html lang="en">'));
    assert.ok(body.includes("An AI agent that"));
    assert.ok(body.includes('class="hero"'));
    assert.ok(!body.includes("{{"), route);
    assert.equal(
      response.headers.get("content-security-policy"),
      landingContentSecurityPolicy,
    );
  }
  for (const route of [
    "/product.html",
    "/system",
    "/system/",
    "/system/index.html",
  ]) {
    const response = await fetch(origin + route, { redirect: "manual" });
    assert.equal(response.status, 308);
    assert.equal(response.headers.get("location"), "/");
  }
  assert.equal((await fetch(`${origin}/`, { method: "POST" })).status, 405);
  assert.equal((await fetch(`${origin}/`, { method: "HEAD" })).status, 200);
  for (const route of [
    "/.env",
    "/AGENTS.md",
    "/retrieve/",
    "/momentum/",
    "/retrieve/script.js",
    "/momentum/styles.css",
    "/hub.css",
    "/product.css",
    "/media/delivery-reply.webp",
    "/website/site.mjs",
    "/messages.en.json",
    "/components.mjs",
    "/hero.mjs",
    "/meeting-demo.mjs",
    "/today.mjs",
    "/hiking-dashboard.mjs",
    "/client/packages/ui/src/icons.ts",
    "/legal/messages.en.json",
    "/legal/pages.json",
    "/legal/review.md",
    "/legal/render.mjs",
    "/legal/browser.test.mjs",
    "/blog/authors.en.json",
    "/blog/messages.en.json",
    "/engineering/render.mjs",
    "/engineering/day/daily-planning.html",
    `${engineeringIndex}messages.en.json`,
    `${engineeringIndex}missing.html`,
    `/blog/posts/${blog.posts[0].slug}.en.md`,
    "/media/birthday-fixture.json",
    "/media/manifest.json",
    "/media/platforms/provenance.json",
    "/media/services/provenance.json",
    "/design/brand/README.md",
    "/%2e%2e%2f.env",
    "/%2e%2e%5c.env",
  ]) {
    assert.equal((await fetch(origin + route)).status, 404, route);
  }
  const analytics = await fetch(`${origin}/analytics-config.js`);
  assert.equal(await analytics.text(), analyticsConfiguration(""));
  for (const asset of [
    "hero.js",
    "hero.css",
    "meeting-demo.js",
    "meeting-demo.css",
    "today.css",
    "plugin-examples.css",
    "briefing.js",
    "travel-story.css",
    "travel-story.js",
    "media/illustrations/dolomites.webp",
    "analytics.js",
    "vendor/posthog-1.447.4.min.js",
    "vendor/posthog-web-vitals-1.447.4.min.js",
    "vendor/posthog-LICENSE.txt",
    "vendor/web-vitals-LICENSE.txt",
  ])
    assert.equal((await fetch(`${origin}/${asset}`)).status, 200);
  assert.equal((await fetch(`${origin}/vendor/README.md`)).status, 404);
  const screenshot = await fetch(`${origin}/media/workspace.webp`);
  assert.equal(screenshot.status, 200);
  assert.equal(screenshot.headers.get("content-type"), "image/webp");
  assert.ok((await screenshot.arrayBuffer()).byteLength > 1000);
  const license = await fetch(`${origin}/media/provider-icons-license.txt`);
  assert.equal(license.status, 200);
  assert.match(await license.text(), /Copyright \(c\) 2023 LobeHub/);
  assert.equal((await fetch(`${origin}/%ZZ`)).status, 400);
  assert.equal(
    (await fetch(`${origin}/design/brand/bend/svg/carry-welcome.svg`)).status,
    200,
  );
});

const radarPath = "/examples/engineering-radar.zip";

async function listen(t, server) {
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  return `http://127.0.0.1:${server.address().port}`;
}

test("the downloadable workspace includes the software and artwork notices", async () => {
  const archive = fileURLToPath(new URL(`.${radarPath}`, import.meta.url));
  const result = spawnSync(
    process.platform === "win32" ? "python" : "python3",
    [
      "-c",
      "import sys, zipfile; sys.stdout.buffer.write(zipfile.ZipFile(sys.argv[1]).read('Engineering Radar/LICENSE.txt'))",
      archive,
    ],
    { encoding: "utf8" },
  );
  assert.equal(result.status, 0, result.stderr);
  const license = await readFile(
    new URL("../LICENSE", import.meta.url),
    "utf8",
  );
  assert.ok(result.stdout.includes(license.trim()));
  assert.match(result.stdout, /artwork are by Situate contributors/);
  assert.ok(
    result.stdout.includes("https://creativecommons.org/licenses/by/4.0/"),
  );
});

test("preview and static output serve the original Engineering Radar ZIP", async (t) => {
  const output = await mkdtemp(join(tmpdir(), "situate-radar-build-"));
  t.after(() => rm(output, { recursive: true, force: true }));
  await build(output, { analyticsToken: "" });
  const files = await readdir(output, { recursive: true });
  assert.deepEqual(
    files.filter((file) => file.endsWith(".zip")),
    [join("examples", "engineering-radar.zip")],
  );
  const bytes = await readFile(new URL(`.${radarPath}`, import.meta.url));
  const manifest = JSON.parse(
    await readFile(new URL("./media/manifest.json", import.meta.url), "utf8"),
  );
  const radar = manifest.downloads.engineeringRadar;
  assert.equal(`/${radar.file}`, radarPath);
  assert.equal(createHash("sha256").update(bytes).digest("hex"), radar.sha256);
  const activity = manifest.images.find(
    (image) => image.file === "engineering-radar/activity.webp",
  );
  assert.equal(
    activity.archiveSha256,
    "9e28c6366a0bd0935ffbb52df7b17795a0cbe1908f511fea35648d5440211ba7",
  );
  const overview = await readFile(
    join(output, engineeringIndex, "index.html"),
    "utf8",
  );
  assert.ok(overview.includes(`ZIP · ${Math.round(bytes.length / 1024)} KB`));
  assert.deepEqual(await readFile(join(output, radarPath)), bytes);
  for (const server of [createPreviewServer(), createBuildServer(output)]) {
    const origin = await listen(t, server);
    for (const method of ["GET", "HEAD"]) {
      const response = await fetch(origin + radarPath, { method });
      assert.equal(response.status, 200);
      assert.equal(response.headers.get("content-type"), "application/zip");
      assert.equal(response.headers.get("x-content-type-options"), "nosniff");
      assert.deepEqual(
        Buffer.from(await response.arrayBuffer()),
        method === "GET" ? bytes : Buffer.alloc(0),
      );
    }
    for (const path of ["/examples//engineering-radar.zip", radarPath + "/"])
      assert.equal((await fetch(origin + path)).status, 404, path);
  }
});

test("other ZIPs and linked substitutes are not public downloads", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "situate-radar-links-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const repository = join(directory, "source");
  await copyWebsiteBuilder(repository);
  const root = join(repository, "website");
  const builder = await import(pathToFileURL(join(root, "site.mjs")).href);
  const origins = [
    await listen(t, builder.createPreviewServer()),
    await listen(t, createBuildServer(root)),
  ];
  for (const path of ["/examples/draft.zip", "/media/engineering-radar.zip"]) {
    await mkdir(dirname(join(root, path)));
    await writeFile(join(root, path), "private");
    for (const origin of origins)
      assert.equal((await fetch(origin + path)).status, 404, path);
  }
  const archive = join(root, radarPath);
  for (const makeLink of [symlink, link]) {
    await makeLink(join(root, "examples/draft.zip"), archive);
    for (const origin of origins)
      assert.equal((await fetch(origin + radarPath)).status, 404);
    await assert.rejects(
      builder.build(join(directory, "output"), { analyticsToken: "" }),
      /Invalid website download: examples\/engineering-radar\.zip/,
    );
    await rm(archive);
  }
});

test("source preview keeps templates, catalogs and assets in their serving roots", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "situate-source-preview-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const source = join(directory, "website");
  await copyWebsiteBuilder(directory);
  await mkdir(join(source, "media"));
  await writeFile(join(source, "index.html"), "<h1>{{title}}</h1>");
  await writeFile(join(source, "messages.en.json"), '{"title":"Preview"}');
  await writeFile(join(directory, "principles.html"), "<h1>Sample</h1>");
  await symlink(
    join(directory, "principles.html"),
    join(source, "principles.html"),
  );
  await writeFile(join(source, "sample.svg"), "<svg/>");
  await symlink(
    join(source, "sample.svg"),
    join(source, "media", "sample.svg"),
  );

  const { createPreviewServer } = await import(
    pathToFileURL(join(source, "site.mjs")).href
  );
  const server = createPreviewServer();
  server.listen(0, "127.0.0.1");
  t.after(() => {
    return new Promise((done) => {
      server.close(done);
    });
  });
  await once(server, "listening");
  const origin = `http://127.0.0.1:${server.address().port}`;
  assert.equal(await (await fetch(origin)).text(), "<h1>Preview</h1>");
  for (const file of ["/principles.html", "/media/sample.svg"])
    assert.equal((await fetch(origin + file)).status, 404, file);

  const outsideMedia = join(directory, "media");
  await mkdir(outsideMedia);
  await writeFile(join(outsideMedia, "sample.svg"), "<svg/>");
  await rm(join(source, "media"), { recursive: true });
  await symlink(outsideMedia, join(source, "media"), "dir");
  assert.equal((await fetch(origin + "/media/sample.svg")).status, 404);

  await writeFile(join(directory, "messages.en.json"), '{"title":"Sample"}');
  await rm(join(source, "messages.en.json"));
  await symlink(
    join(directory, "messages.en.json"),
    join(source, "messages.en.json"),
  );
  assert.equal((await fetch(origin)).status, 404);
});

test("all pages share navigation and footer in preview and static output", async (t) => {
  const messages = JSON.parse(
    await readFile(new URL("./messages.en.json", import.meta.url), "utf8"),
  );
  const pages = JSON.parse(
    await readFile(new URL("./legal/pages.json", import.meta.url), "utf8"),
  );
  assert.deepEqual(
    pages.map((page) => page.path),
    legalLinks.map((link) => link.href),
  );
  const server = createPreviewServer();
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(
    () =>
      new Promise((done) => {
        server.close(done);
      }),
  );
  const destination = await mkdtemp(join(tmpdir(), "situate-shared-shell-"));
  t.after(() => rm(destination, { recursive: true, force: true }));
  await mkdir(join(destination, "blog"));
  await writeFile(join(destination, "blog/old-post.html"), "Old post");
  const section = join(destination, engineeringIndex);
  await mkdir(section, { recursive: true });
  await writeFile(join(section, "old.html"), "Old article");
  const sibling = join(destination, "use-cases", "other.html");
  await writeFile(sibling, "Other use case");
  await build(destination);
  await assert.rejects(readFile(join(section, "old.html")), { code: "ENOENT" });
  assert.equal(await readFile(sibling, "utf8"), "Other use case");
  await assert.rejects(readFile(join(destination, "blog/old-post.html")), {
    code: "ENOENT",
  });
  const origin = `http://127.0.0.1:${server.address().port}`;
  for (const route of [
    "/",
    "/principles.html",
    "/blog/",
    ...engineeringPaths,
    ...blog.posts.map(({ slug }) => `/blog/${slug}.html`),
    ...Array.from(
      new Set(blog.posts.map(({ author }) => author)),
      (author) => `/blog/authors/${author}.html`,
    ),
    ...pages.map((page) => page.path),
  ]) {
    const response = await fetch(origin + route);
    assert.equal(response.status, 200);
    assert.equal(response.headers.get("x-robots-tag"), "noindex, nofollow");
    const content = await response.text();
    assert.ok(
      content.includes(`rel="canonical" href="https://getsituate.com${route}"`),
    );
    assert.doesNotMatch(content, /<meta\b[^>]*\bnoindex\b/i);
    assert.equal(
      content,
      await readFile(
        join(
          destination,
          route.slice(1),
          route.endsWith("/") ? "index.html" : "",
        ),
        "utf8",
      ),
    );
    assert.ok(
      content.includes(
        renderHeader(messages, {
          home: route === "/",
          progress: route === "/",
          pathname: route,
        }),
      ),
    );
    const main = content.match(/<main\b[\s\S]*?<\/main>/)?.[0];
    if (route === "/") assert.ok(main.includes(`href="${engineeringIndex}"`));
    if (route.startsWith(engineeringIndex)) {
      assert.match(main, /href="#workspace">Try Alex’s workspace\s*</, route);
      assert.ok(main.includes(`href="${radarPath}" download`), route);
      assert.match(main, /href="\/#download">Situate<\/a>/, route);
      if (route.endsWith("/scheduled-work.html")) {
        assert.match(main, /This device/);
        assert.match(main, /08:30 Berlin time/);
        assert.doesNotMatch(main, /\b(?:your|that|this) Mac\b/);
      }
      const setup = main.match(
        /<section [^>]*id="workspace"[^>]*>([\s\S]*?)<\/section>/,
      )[1];
      assert.match(setup, /macOS and Windows/);
      assert.match(setup, /simulated data/);
      assert.match(
        setup,
        /Continue without AI[\s\S]*Plugins on this device[\s\S]*Enable/,
      );
      assert.match(
        main,
        /href="\/media\/engineering-radar\/[\w-]+\.webp" data-viewer/,
      );
      const navigation = content.match(
        /<nav class="eng-nav"[\s\S]*?<\/nav>/,
      )[0];
      assert.ok(navigation.includes(`href="${route}" aria-current="page"`));
      assert.ok(navigation.includes(`href="${engineeringIndex}"`));
      if (route === engineeringIndex) {
        assert.match(
          main,
          /built his own morning planner in Situate with custom plugins/,
        );
        const index = main.match(
          /<section [^>]*id="workday"[\s\S]*?<\/section>/,
        )[0];
        const links = Array.from(
          index.matchAll(/href="([^"]+)"/g),
          (match) => match[1],
        );
        assert.deepEqual(links.sort(), engineeringPaths.slice(1).sort());
      }
    }
    const guides = {
      "/": [
        "connect-your-calendar",
        "turn-email-into-tasks",
        "connect-an-ai-provider",
        "build-a-personal-dashboard",
        "build-a-morning-email-briefing",
        "connect-an-email-account-with-imap",
        "connect-openai-compatible-server",
        "understand-connections-and-sources",
        "save-an-email-draft",
      ],
      "/principles.html": [
        "understand-connections-and-sources",
        "connect-an-ai-provider",
        "connect-openai-compatible-server",
      ],
    };
    for (const id of guides[route] ?? []) {
      assert.ok(main.includes(`href="/guides/${id}.html"`), id);
    }
    const footer = renderFooter(messages, { pathname: route });
    assert.ok(content.includes(footer));
    assert.ok(
      footer.includes(
        `href="/principles.html"${route === "/principles.html" ? ' aria-current="page"' : ""}>Principles</a>`,
      ),
    );
    for (const [path, label] of [
      ["", "Source code"],
      ["/issues", "Report an issue"],
      ["#contributing", "How to contribute"],
      ["/blob/main/LICENSING.md", "Licensing and reuse"],
    ]) {
      assert.ok(
        footer.includes(
          `href="https://github.com/getsituate/situate${path}">${label}</a>`,
        ),
      );
    }
    assert.equal([...content.matchAll(/<footer\b/g)].length, 1);
    assert.equal([...content.matchAll(/<header class="header"/g)].length, 1);
    assert.doesNotMatch(content, /class="motion(?:-dock)?"/);
    assert.match(content, /href="\/components.css"/);
    assert.match(content, /<script src="\/navigation.js" defer><\/script>/);
    assert.match(content, /<details class="mobile-menu">/);
    assert.doesNotMatch(content, /\{\{/);
    const head = await fetch(origin + route, { method: "HEAD" });
    assert.equal(head.status, 200);
    assert.equal(await head.text(), "");
    assert.equal((await fetch(origin + route, { method: "POST" })).status, 405);
    if (route !== "/") {
      assert.doesNotMatch(
        content,
        /src="(?:\.\/)?script.js"|class="motion"|class="page-progress"/,
      );
      if (route.startsWith("/blog/") && route !== "/blog/")
        assert.ok(content.includes('href="/blog/" aria-current="location"'));
      else assert.match(content, /aria-current="page"/);
    }
  }
  for (const path of [
    "/components.css",
    "/principles.css",
    "/blog/styles.css",
    ...["styles", "day", "review", "context", "tools"].map(
      (name) => `${engineeringIndex}${name}.css`,
    ),
    "/legal/styles.css",
  ]) {
    const response = await fetch(origin + path);
    assert.equal(response.status, 200);
    assert.match(response.headers.get("content-type"), /^text\/css/);
    assert.equal(
      await response.text(),
      await readFile(join(destination, path.slice(1)), "utf8"),
    );
  }
  const notePath = "/examples/weekend-plans.txt";
  const note = await fetch(origin + notePath);
  assert.equal(note.status, 200);
  assert.match(note.headers.get("content-type"), /^text\/plain/);
  const markdown = await note.text();
  assert.equal(markdown, await readFile(join(destination, notePath), "utf8"));
  assert.equal(markdown, messages["principles.note.markdown"] + "\n");
  for (const sample of ["website", "workshop"]) {
    const path = "/examples/" + sample + ".txt";
    const response = await fetch(origin + path);
    assert.equal(response.status, 200);
    assert.match(response.headers.get("content-type"), /^text\/plain/);
    const note = await response.text();
    assert.equal(note, await readFile(join(destination, path), "utf8"));
    assert.match(note, /^# .+\n/);
  }
  for (const sample of ["draft", "accountant", "leipzig"]) {
    assert.equal(
      (await fetch(origin + "/examples/" + sample + ".txt")).status,
      404,
    );
  }

  const navigation = await fetch(origin + "/navigation.js");
  assert.equal(navigation.status, 200);
  assert.match(navigation.headers.get("content-type"), /^text\/javascript/);
  assert.equal(
    await navigation.text(),
    await readFile(join(destination, "navigation.js"), "utf8"),
  );
  assert.deepEqual(await readdir(join(destination, "legal")), ["styles.css"]);
});

test("blog bylines and structured data lead to the same author profile", async (t) => {
  const server = createPreviewServer();
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => server.close());
  const origin = `http://127.0.0.1:${server.address().port}`;
  const schema = (html) =>
    JSON.parse(
      html.match(/<script type="application\/ld\+json">(.+)<\/script>/)[1],
    );
  const index = await fetch(origin + "/blog");
  assert.equal(index.url, origin + "/blog/");
  const listing = await index.text();
  const data = schema(listing);
  assert.equal(data["@type"], "Blog");
  const sources = await readdir(new URL("./blog/posts/", import.meta.url));
  assert.deepEqual(
    data.blogPost.map(({ url }) => new URL(url).pathname).sort(),
    sources
      .filter((file) => !file.startsWith("."))
      .map((file) => "/blog/" + file.replace(/\.en\.md$/, ".html"))
      .sort(),
  );
  const dates = data.blogPost.map((post) => post.datePublished);
  assert.deepEqual(
    dates,
    blog.posts
      .map((post) => post.date)
      .sort()
      .reverse(),
  );
  for (const { slug, title, author, date, cover, coverAlt } of blog.posts) {
    const path = `/blog/${slug}.html`;
    const profile = `/blog/authors/${author}.html`;
    assert.ok(listing.includes(`href="${path}"`));
    const html = await fetch(origin + path).then((response) => response.text());
    assert.ok(html.includes(`<time datetime="${date}">`));
    assert.ok(html.includes(`<a rel="author" href="${profile}">`));
    const post = schema(html);
    assert.equal(post["@type"], "BlogPosting");
    assert.equal(post.headline, title);
    assert.equal(post.datePublished, date);
    assert.equal(post.author.name, blog.authors[author].name);
    assert.equal(post.author.url, "https://getsituate.com" + profile);
    assert.equal(post.mainEntityOfPage, "https://getsituate.com" + path);
    assert.equal(post.image, `https://getsituate.com/media/blog/${cover}`);
    assert.ok(
      html.includes(
        `class="cover" src="/media/blog/${cover}" alt="${escapeHtml(coverAlt)}"`,
      ),
    );
    const archive = await fetch(origin + profile).then((response) =>
      response.text(),
    );
    assert.equal(schema(archive)["@type"], "ProfilePage");
    assert.equal(schema(archive).mainEntity["@id"], post.author["@id"]);
    const { photo } = blog.authors[author];
    if (photo) {
      const src = `/media/blog/${photo}`;
      for (const page of [listing, html, archive])
        assert.ok(page.includes(`class="avatar" src="${src}" alt=""`));
      assert.equal(post.author.image, `https://getsituate.com${src}`);
      assert.equal(schema(archive).mainEntity.image, post.author.image);
      assert.ok(
        archive.includes(`property="og:image" content="${post.author.image}"`),
      );
    }
    assert.ok(archive.includes(`href="${path}"`));
  }
});

const samplePost = `---
title: A walk
author: lee
date: 2026-03-01
cover: map.jpg
coverAlt: A map of the town.
description: >
  A walk
  through town.
---

## A turn

Take the **first** left.
`;

test("a Markdown post with a cover appears on the blog and author page", async (t) => {
  const root = await mkdtemp(join(tmpdir(), "situate-blog-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  await mkdir(join(root, "blog/posts"), { recursive: true });
  await mkdir(join(root, "media/blog"), { recursive: true });
  await writeFile(
    join(root, "blog/authors.en.json"),
    JSON.stringify({
      lee: { name: "Lee", bio: "Writer" },
    }),
  );
  const file = join(root, "blog/posts/walk.en.md");
  await writeFile(file, samplePost.replaceAll("\n", "\r\n"));
  await assert.rejects(
    readBlog(root),
    /walk.en.md: missing blog image map.jpg/,
  );
  await copyFile(
    new URL("./media/blog/dictated-notes.jpg", import.meta.url),
    join(root, "media/blog/map.jpg"),
  );
  const shared = JSON.parse(
    await readFile(new URL("./messages.en.json", import.meta.url)),
  );
  const { files, paths } = renderBlog(await readBlog(root), shared);
  assert.deepEqual(paths, [
    "/blog/",
    "/blog/walk.html",
    "/blog/authors/lee.html",
  ]);
  const html = files.get("blog/walk.html");
  assert.match(html, /<h2>A turn<\/h2>/);
  assert.match(html, /Take the <strong>first<\/strong> left\./);
  assert.ok(
    html.includes(
      'class="cover" src="/media/blog/map.jpg" alt="A map of the town."',
    ),
  );
  assert.ok(
    html.includes(
      'property="og:image" content="https://getsituate.com/media/blog/map.jpg"',
    ),
  );
  for (const page of ["blog/index.html", "blog/authors/lee.html"]) {
    assert.match(files.get(page), /href="\/blog\/walk.html">A walk<\/a>/);
    assert.match(files.get(page), /A walk through town\./);
  }
});

test("post discovery rejects misnamed articles instead of omitting them", async (t) => {
  const root = await mkdtemp(join(tmpdir(), "situate-blog-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  await mkdir(join(root, "blog/posts"), { recursive: true });
  await writeFile(join(root, "blog/authors.en.json"), "{}");
  await mkdir(join(root, "media/blog"), { recursive: true });
  for (const name of ["walk.md", "walk.en.MD"]) {
    const path = join(root, "blog/posts", name);
    await writeFile(path, samplePost);
    await assert.rejects(readBlog(root), {
      message: `${name}: expected <slug>.en.md`,
    });
    await rm(path);
  }
});

test("incomplete or ambiguous article sources identify the offending file", () => {
  for (const [source, error] of [
    ["Just a paragraph", /walk.en.md: missing YAML/],
    [samplePost.replace("A walk", " "), /walk.en.md: missing or invalid title/],
    [
      samplePost.replace("cover: map.jpg\ncoverAlt: A map of the town.\n", ""),
      /walk\.en\.md: missing or invalid cover$/,
    ],
    [
      samplePost.replace("cover: map.jpg", 'cover: "  "'),
      /walk\.en\.md: missing or invalid cover$/,
    ],
    [
      samplePost.replace("coverAlt: A map of the town.\n", ""),
      /walk.en.md: missing or invalid coverAlt/,
    ],
    [
      samplePost.replace("author:", "slug: other\nauthor:"),
      /walk.en.md: unknown field slug/,
    ],
    [
      samplePost.replace("title:", "title: Other\ntitle:"),
      /walk.en.md: .*unique/,
    ],
    ...[
      "",
      "[link]: https://example.com",
      "<!-- notes -->",
      "<p>&nbsp;</p>",
    ].map((body) => [
      samplePost.slice(0, samplePost.indexOf("##")) + body,
      /walk\.en\.md: missing article text/,
    ]),
  ])
    assert.throws(() => parsePost("walk.en.md", source), error);
});

test("author archives only include their own posts, ordered by publication date", async () => {
  const shared = JSON.parse(
    await readFile(new URL("./messages.en.json", import.meta.url)),
  );
  const authors = {
    lee: { name: "Lee", bio: "Writer" },
    sam: { name: "Sam", bio: "Editor" },
  };
  const posts = ["lee", "sam", "lee"].map((author, i) => ({
    author,
    slug: `entry-${i}`,
    date: `2026-04-0${i + 1}`,
    title: `Entry ${i}`,
    description: "Notes",
    body: "<p>Example</p>",
    cover: "paper.jpg",
    coverAlt: "A folded sheet of paper.",
  }));
  const render = () => renderBlog({ authors, posts }, shared);
  const { files } = render();
  const lee = files.get("blog/authors/lee.html");
  assert.match(lee, /Entry 2[\s\S]*Entry 0/);
  assert.ok(lee.includes('<span class="avatar" aria-hidden="true">L</span>'));
  assert.doesNotMatch(lee, /Entry 1/);
  const sam = files.get("blog/authors/sam.html");
  assert.match(sam, /Entry 1/);
  assert.doesNotMatch(sam, /Entry [02]/);
  posts[0].date = "2026-02-30";
  assert.throws(render, /Invalid publication date/);
  posts[0].date = "2026-04-01";
  posts[0].author = "missing";
  assert.throws(render, /Invalid blog/);
  posts[0].author = "lee";
  posts[0].slug = "index";
  assert.throws(render, /Duplicate blog path/);
});

test("privacy notice covers production delivery and app processing without a legacy self-link", async () => {
  const pages = JSON.parse(
    await readFile(new URL("./legal/pages.json", import.meta.url), "utf8"),
  );
  const messages = {
    ...JSON.parse(
      await readFile(new URL("./messages.en.json", import.meta.url), "utf8"),
    ),
    ...JSON.parse(
      await readFile(
        new URL("./legal/messages.en.json", import.meta.url),
        "utf8",
      ),
    ),
  };
  const privacy = pages.find((page) => page.id === "privacy");
  const html = renderLegalPage(privacy, messages);
  const sections = new Map(
    privacy.sections.map((section) => [section.id, section]),
  );
  for (const id of [
    "scope",
    "website-hosting",
    "downloads-and-updates",
    "app-workspaces",
    "app-ai-connections",
    "app-tools-and-remote-content",
    "app-diagnostics",
    "app-usage-analytics",
    "synchronization",
    "sync-service-analytics",
    "platform-updates",
    "your-rights",
    "right-to-object",
  ]) {
    assert.ok(sections.has(id), id);
    assert.ok(html.includes(`href="#${id}"`), id);
    assert.ok(html.includes(`id="${id}"`), id);
  }
  const blocks = privacy.sections.flatMap((section) => section.blocks);
  for (const block of blocks.filter((entry) => entry.type === "link")) {
    const destination = new URL(block.href);
    assert.ok(
      !["getsituate.com", "reboot.getsituate.com"].includes(
        destination.hostname,
      ) || destination.pathname !== privacy.path,
      `Privacy link must not point back to the replacement notice: ${block.href}`,
    );
  }
  const scope = sections.get("scope").blocks;
  assert.deepEqual(scope, [{ type: "paragraph", key: "privacy.scope.body" }]);
  assert.match(messages[scope[0].key], /getsituate\.com/);
  assert.match(
    messages[scope[0].key],
    /macOS, Windows and iOS builds of Situate distributed or linked through this website or Apple/,
  );
  assert.doesNotMatch(html, /prototype|new Situate client|new Situate app/i);
  assert.match(
    messages["privacy.controller.body"],
    /website, waitlist, release delivery, synchronization service \(including analytics\), bug reports, support portal and correspondence/,
  );
  assert.doesNotMatch(
    messages["privacy.controller.body"],
    /processing described in this notice/,
  );
  assert.ok(!("privacy.scope.link" in messages));
  const service = sections
    .get("synchronization")
    .blocks.map(({ key }) => messages[key])
    .join(" ");
  assert.match(messages["privacy.scope.body"], /sync\.getsituate\.com/);
  assert.match(html, /admin\.getsituate\.com/);
  assert.match(
    html,
    /support staff can read submitted reports for up to 30 days/,
  );
  assert.match(html, /Deleting your account does not delete a report/);
  assert.match(html, /cookie to keep them signed in for up to 30 minutes/);
  assert.match(
    html,
    /sending a bug report or visiting the public website does not set this cookie/,
  );
  assert.match(
    service,
    /support staff can look up your account ID and email address/,
  );
  assert.match(service, /does not show device or workspace names/);
  assert.match(service, /Mailgun, our email delivery provider/);
  assert.match(service, /names of your devices and synced workspaces/);
  assert.match(service, /three log files of 10 MiB each/);
  assert.match(service, /while your account is active/);
  assert.match(
    service,
    /During the pilot, we may reset or delete online copies/,
  );
  assert.match(service, /Deleting your account/);
  assert.match(service, /encrypted nightly backups/);
  assert.match(service, /scheduled to expire after seven days/);
  const sync = sections
    .get("sync-service-analytics")
    .blocks.map(({ key }) => messages[key])
    .join(" ");
  assert.match(sync, /PostHog Cloud EU/);
  assert.match(sync, /usage and error events/);
  assert.match(sync, /single identifier for the entire service/);
  assert.match(sync, /Website and app analytics settings do not control/);
  for (const section of privacy.sections) {
    assert.ok(html.includes(messages[section.headingKey]));
    for (const block of section.blocks) {
      for (const key of block.keys || [block.key]) {
        assert.equal(typeof messages[key], "string", key);
        assert.ok(messages[key].length > 0, key);
      }
    }
  }
  assert.match(html, /three files of 10 MiB per container/);
  assert.match(html, /not a fixed retention period/);
  assert.match(html, /weekly rotation with up to four rotated files/);
  assert.match(
    html,
    /does not guarantee deletion after a fixed number of days/,
  );
  assert.match(html, /256 MiB logical budget and 4 MiB segments/);
  assert.match(html, /not anonymous/);
  assert.match(html, /retains events for one year/);
  assert.match(html, /next monthly cleanup/);
  assert.match(
    html,
    /processing outside the European Economic Area, including in the United States/,
  );
  assert.match(html, /EU Standard Contractual Clauses \(Module 2\)/);
  assert.ok(html.includes('href="https://posthog.com/subprocessors"'));
  assert.doesNotMatch(html, /Contact us for the retention period/);
  assert.match(html, /Apple.*App Store privacy information/);
  assert.doesNotMatch(
    html,
    /<a\b[^>]*href="https:\/\/getsituate\.com\/privacy\.html"/,
  );
  assert.doesNotMatch(html, /privacy\.scope\.link|\{\{/);
});

test("legal renderer escapes copy and rejects unsafe links, IDs and missing strings", async () => {
  const shared = JSON.parse(
    await readFile(new URL("./messages.en.json", import.meta.url), "utf8"),
  );
  const page = {
    path: "/privacy.html",
    titleKey: "title",
    sections: [
      {
        id: "details",
        headingKey: "title",
        blocks: [{ type: "paragraph", key: "body" }],
      },
    ],
  };
  const messages = { ...shared, title: "<Title>", body: '<script>"&' };
  assert.match(renderLegalPage(page, messages), /&lt;script&gt;&quot;&amp;/);
  assert.throws(() => renderLegalPage(page, shared), /Missing translation/);
  for (const href of [
    "javascript:alert(1)",
    "//example.com",
    "data:text/html,test",
  ]) {
    const unsafe = structuredClone(page);
    unsafe.sections[0].blocks = [{ type: "link", key: "title", href }];
    assert.throws(() => renderLegalPage(unsafe, messages), /Unsupported link/);
  }
  const duplicate = structuredClone(page);
  duplicate.sections.push(duplicate.sections[0]);
  assert.throws(
    () => renderLegalPage(duplicate, messages),
    /Invalid or duplicate section ID/,
  );
  for (const id of ["main", "top", 'bad"id']) {
    const invalid = structuredClone(page);
    invalid.sections[0].id = id;
    assert.throws(
      () => renderLegalPage(invalid, messages),
      /Invalid or duplicate section ID/,
    );
  }
});

test("download controls identify five platforms without linking to unavailable files", async () => {
  const template = await readFile(
    new URL("./index.html", import.meta.url),
    "utf8",
  );
  const messages = JSON.parse(
    await readFile(new URL("./messages.en.json", import.meta.url), "utf8"),
  );
  const html = render(template, messages);
  const controls = [
    ...html.matchAll(/<a\b[^>]*data-platform="([^"]+)"[^>]*>/g),
  ];
  assert.deepEqual(
    controls.map((match) => match[1]),
    ["macos"],
  );
  assert.match(controls[0][0], /aria-disabled="true"/);
  assert.doesNotMatch(controls[0][0], /href=/);
  assert.match(controls[0][0], /aria-describedby="macos-availability"/);
  const windowsButtons = [
    ...html.matchAll(
      /<button\b[^>]*data-windows-architecture="([^"]+)"[^>]*>/g,
    ),
  ];
  assert.deepEqual(
    windowsButtons.map((match) => match[1]),
    ["x64", "arm64"],
  );
  for (const [markup] of windowsButtons)
    assert.match(markup, /aria-haspopup="dialog"\s+disabled/);
  assert.match(html, /<dialog\b[^>]*id="windows-download-dialog"/);
  assert.doesNotMatch(html, /<a\b[^>]*href="[^"]*\.exe"/);
  const links = [
    ...html.matchAll(/<a\b[^>]*data-waitlist-platform="([^"]+)"[^>]*>/g),
  ];
  assert.deepEqual(
    links.map((match) => match[1]),
    ["linux", "ios", "android"],
  );
  for (const [markup] of links) {
    assert.match(markup, /href="#platform-waitlist"/);
    assert.match(markup, /aria-label="Join the [^"]+ waitlist"/);
  }
  assert.match(html, /Coming soon/);
  assert.match(html, /Download currently unavailable/);
  assert.match(html, /src="\.\/download.js" defer/);
  assert.match(html, /id="load-platform-waitlist"[^>]*hidden/);
  assert.match(html, /id="platform-waitlist-status"\s+role="status"/);
  assert.match(html, /href="\/privacy.html#platform-updates"/);
  assert.doesNotMatch(html, /<script[^>]*src="https:/);
  assert.equal(
    [...html.matchAll(/href="#download"/g)].length,
    5,
    "The header, introduction, demo, full-screen result and setup questions lead to the download section",
  );
  assert.match(html, /id="download"\s+aria-labelledby="download-title"/);
});

test("waitlist CSP matches deployment and keeps script and form restrictions", async () => {
  for (const service of ["production", "website"]) {
    const nginx = await readFile(
      new URL(
        `../infrastructure/${service}/docker/nginx.conf`,
        import.meta.url,
      ),
      "utf8",
    );
    assert.ok(
      nginx.includes(
        `Content-Security-Policy "${landingContentSecurityPolicy}"`,
      ),
      `${service} must serve the same policy as the website preview`,
    );
  }
  const directives = new Map(
    landingContentSecurityPolicy.split("; ").map((directive) => {
      const [name, ...sources] = directive.split(" ");
      return [name, sources];
    }),
  );
  for (const name of ["script-src", "frame-src", "connect-src"])
    assert.ok(
      directives.get(name).includes("https://www.recaptcha.net/recaptcha/"),
      `${name} must allow the reCAPTCHA host used by EmailOctopus`,
    );
  assert.doesNotMatch(landingContentSecurityPolicy, /posthog\.com/);
  assert.match(landingContentSecurityPolicy, /form-action 'none'/);
  assert.match(
    landingContentSecurityPolicy,
    /connect-src 'self' https:\/\/eocampaign1.com/,
  );
  assert.doesNotMatch(
    landingContentSecurityPolicy,
    /unsafe-eval|script-src[^;]*unsafe-inline|\*/,
  );
});

test("platform artwork preserves its sources and exposes attribution", async () => {
  const base = new URL("./media/platforms/", import.meta.url);
  const { assets } = JSON.parse(
    await readFile(new URL("provenance.json", base), "utf8"),
  );
  assert.deepEqual(
    assets.map((asset) => asset.file),
    ["windows.svg", "linux.png", "android.svg"],
  );
  const template = await readFile(
    new URL("./index.html", import.meta.url),
    "utf8",
  );
  const messages = JSON.parse(
    await readFile(new URL("./messages.en.json", import.meta.url), "utf8"),
  );
  const html = render(template, messages);
  for (const asset of assets) {
    const bytes = await readFile(new URL(asset.file, base));
    assert.equal(
      createHash("sha256").update(bytes).digest("hex"),
      asset.sha256,
    );
    assert.ok(bytes.length < 24 * 1024);
    assert.ok(!html.includes(`src="./media/platforms/${asset.file}"`));
    if (asset.file.endsWith(".svg")) {
      assert.doesNotMatch(
        bytes.toString(),
        /<script\b|<foreignObject\b|onload=|(?:href|url\()\s*["']?https?:/i,
      );
    }
  }
  assert.equal([...html.matchAll(/data-download-platform="/g)].length, 5);
  assert.match(html, /class="download-featured" hidden/);
  assert.match(html, /class="download-art" aria-hidden="true"/);
  for (const file of [
    "background-offset-discs.svg",
    "reading-lamp.svg",
    "open-book.svg",
    "ribbon-cup.svg",
  ]) {
    assert.ok(html.includes(`src="/design/brand/assets/${file}"`));
  }
  assert.doesNotMatch(html, /platform-icon|platform-device|download-card/);
  assert.doesNotMatch(html, /platform-credits|platform-waitlist-privacy/);
  assert.ok(!html.includes("Opens a form using"));
  const pages = JSON.parse(
    await readFile(new URL("./legal/pages.json", import.meta.url), "utf8"),
  );
  const legalMessages = JSON.parse(
    await readFile(
      new URL("./legal/messages.en.json", import.meta.url),
      "utf8",
    ),
  );
  const legalHtml = renderLegalPage(
    pages.find((page) => page.id === "legal-notice"),
    { ...messages, ...legalMessages },
  );
  assert.match(legalHtml, /id="icon-credits"/);
  assert.match(legalHtml, /Larry Ewing using The GIMP/);
  assert.ok(
    legalHtml.includes(
      assets.find((asset) => asset.file === "android.svg").attribution,
    ),
  );
  assert.match(
    legalHtml,
    /href="https:\/\/creativecommons.org\/licenses\/by\/3.0\/"/,
  );
});

test("landing turns a morning question into a reusable agenda before the plugin demo", async () => {
  const messages = JSON.parse(
    await readFile(new URL("./messages.en.json", import.meta.url), "utf8"),
  );
  const html = render(
    await readFile(new URL("./index.html", import.meta.url), "utf8"),
    messages,
  );
  const main = html.match(/<main[\s\S]*?<\/main>/)[0];
  const hero = main.slice(0, main.indexOf("</section>"));
  assert.match(hero, /An AI agent/);
  assert.match(hero, /build tools that follow your rules/);
  assert.match(hero, /Free and open source/);
  assert.match(hero, /href="#try"/);
  assert.match(hero, /without changing how you work/);
  assert.match(hero, /build or adapt a plugin/);
  assert.doesNotMatch(hero, /weekly review/i);
  assert.match(hero, /Switch AI providers.*local Markdown files/);
  assert.match(
    hero,
    /compatible AI model on your computer or a server you control/,
  );
  assert.match(hero, /Optional sync is end-to-end encrypted/);
  assert.match(hero, /coding assistant/);
  assert.match(hero, /Who am I meeting today[\s\S]*Thursday, June 11/);
  assert.match(hero, /Build me a daily agenda[\s\S]*where we left off/);
  assert.match(
    hero,
    /I ask this every morning[\s\S]*Why not build a view for it/,
  );
  assert.match(hero, /The next morning\./);
  assert.match(hero, /Files[\s\S]*Today[\s\S]*Friday, June 12/);
  const fallback = hero.match(/<noscript>([\s\S]*?)<\/noscript>/)[1];
  assert.match(fallback, /src="\/media\/projects\.webp"/);
  assert.match(
    fallback,
    /data-title="[^"]*Scripted example, including timing"/,
  );
  assert.doesNotMatch(
    hero,
    /accountant|Usage fees may apply|pilot|internal iOS beta|macOS and Windows|Replay opening|<figcaption>/,
  );
  assert.match(hero, /href="#download"/);
  assert.doesNotMatch(
    main,
    /(?:href="#|id=")sample-notes|Try a different example/,
  );
  assert.ok(
    main.includes('href="/guides/build-a-weekly-review.html#sample-notes"'),
  );
  assert.match(main, /href="\/principles.html"/);
  const ids = [...html.matchAll(/\bid="([^"]+)"/g)].map((m) => m[1]);
  assert.equal(new Set(ids).size, ids.length);
  for (const id of ["try", "plugins", "story", "questions", "download"])
    assert.ok(ids.includes(id));
  const trial = main.split('id="try"')[1].split("</section>")[0];
  assert.doesNotMatch(trial, /projects\.webp/);
  const [intro, stage] = trial.split('<div class="meeting-stage">');
  assert.match(intro, /building a plugin with Situate/);
  assert.match(intro, /calendar and your notes/);
  assert.match(intro, /Open a meeting.*each person/);
  assert.doesNotMatch(intro, /Maya|Daniel|website launch/i);
  assert.equal((stage.match(/Interactive demo/g) ?? []).length, 1);
  assert.doesNotMatch(
    trial,
    /sample data|simulated|scripted|limit access|no sign-in|\bdownload="/i,
  );
  assert.match(stage, /Studio — Situate/);
  const appointments = (section) =>
    section.match(
      /<time>\d\d:\d\d<\/time>[\s\S]*?data-detail="topic">[^<]+<\/span>/g,
    );
  const preview = appointments(hero);
  assert.equal(preview.length, 4);
  assert.deepEqual(appointments(stage), preview);
  const illustrations = preview.map(
    (card) =>
      card.match(
        /<svg class="day-art"[^>]*aria-hidden="true">([\s\S]+?)<\/svg>/,
      )[1],
  );
  assert.equal(new Set(illustrations).size, 4);
  assert.match(
    preview[0],
    /Maya approved the layout\. Daniel picked frames 8 and 12/,
  );
  assert.match(trial, /href="\/guides\/connect-your-calendar.html"/);
  assert.doesNotMatch(
    trial,
    /<(?:form|textarea|iframe)\b|(?:href|src)="https?:/,
  );
  const inputs = trial.match(/<input\b[^>]+>/g);
  assert.equal(inputs.length, 1);
  assert.match(inputs[0], /type="search"/);
  assert.doesNotMatch(inputs[0], /\b(?:name|form)=/);
  assert.ok(trial.includes(messages["demo.request"]));
  assert.equal([...trial.matchAll(/class="demo-history"/g)].length, 2);
  const notes = [...trial.matchAll(/class="demo-link" data-go="([^"]+)"/g)].map(
    ([, id]) => id,
  );
  const files = [...trial.matchAll(/data-go="([^"]+)" data-guest=/g)].map(
    ([, id]) => id,
  );
  assert.equal(new Set(notes).size, 10);
  assert.deepEqual(files.sort(), notes.sort());
  assert.equal([...trial.matchAll(/data-calendar="/g)].length, 2);
  assert.equal(
    [...trial.matchAll(/<button type="button" class="day-event /g)].length,
    4,
  );
  const screens = [...trial.matchAll(/data-screen="([^"]+)"/g)].map(
    (match) => match[1],
  );
  assert.equal(screens.length, new Set(screens).size);
  for (const [, target] of trial.matchAll(/data-go="([^"]+)"/g)) {
    assert.ok(screens.includes(target), target);
  }
  assert.match(trial, /Adapt plugin/);
  const plugins = main.split('id="plugins"')[1].split("</section>")[0];
  assert.ok(plugins.includes('href="/guides/build-a-personal-dashboard.html"'));
  assert.ok(
    plugins.includes('href="/guides/build-a-morning-email-briefing.html"'),
  );
  assert.match(plugins, /src="\/media\/illustrations\/dolomites\.webp"/);
  assert.match(plugins, /GPS tracks[\s\S]*Training plan\.md/);
  assert.equal([...plugins.matchAll(/type="radio"/g)].length, 2);
  assert.doesNotMatch(plugins, /<(?:form|iframe)\b|(?:href|src)="https?:/);
  assert.match(plugins, /Activity[\s\S]*Every day at 8:00 AM[\s\S]*Run now/);
  assert.match(plugins, /Suggested replies[\s\S]*Stocks on your watchlist/);
});

test("one request turns the accountant’s email into a draft with driving distances", async () => {
  const messages = JSON.parse(
    await readFile(new URL("./messages.en.json", import.meta.url), "utf8"),
  );
  const html = render(
    await readFile(new URL("./index.html", import.meta.url), "utf8"),
    messages,
  );
  const story = html.split('id="story"')[1].split("</section>")[0];
  const requests = [...story.matchAll(/<blockquote>([^<]+)<\/blockquote>/g)];
  assert.deepEqual(
    requests.map((match) => match[1]),
    [
      "“My accountant just emailed me. Please gather what you need and save a draft reply.”",
    ],
  );
  assert.match(
    story,
    /accountant-inbox\.webp[\s\S]*<blockquote>[\s\S]*accountant-chat\.webp[\s\S]*accountant-draft\.webp/,
  );
  assert.match(
    story,
    /calendar[\s\S]*notes[\s\S]*June’s workshop moved online[\s\S]*meeting in Dresden/,
  );
  assert.match(
    story,
    /route planner[\s\S]*estimates 122 km[\s\S]*192 km from Berlin[\s\S]*one-way distances in Excel/,
  );
  assert.match(
    story,
    /March parking receipt in Paperless[\s\S]*September hotel bill in Nextcloud/,
  );
  assert.match(story, /in Drafts[\s\S]*Nothing has been sent/);
  assert.match(
    story,
    /download the 9 October invoice from Hotel Linden’s booking portal[\s\S]*next few days/,
  );
  assert.doesNotMatch(
    story,
    /\bdownload=|\/examples\/|scripted|set up in advance|follow-up|questions\.pdf|20 questions|question 20|19 answers|train ticket/i,
  );
});

test("landing separates the free app from AI provider charges", async () => {
  const messages = JSON.parse(
    await readFile(new URL("./messages.en.json", import.meta.url), "utf8"),
  );
  const template = await readFile(
    new URL("./index.html", import.meta.url),
    "utf8",
  );
  const html = render(template, messages);
  const content = html.replace(/<[^>]*>/g, " ");
  assert.match(content, /The entire app is free\./);
  assert.match(content, /AI pricing depends on the provider you choose/);
  const faq = html.split('id="questions"')[1].split("</section>")[0];
  assert.doesNotMatch(faq, /Each workspace is for one person/);
  assert.match(faq, /Windows 10 \(22H2\) or later/);
  assert.match(faq, /How do you plan to make money\?/);
  assert.match(faq, /The app and our sync service are free today/);
  assert.match(
    faq,
    /plan to keep the app free and charge a fee if you choose to sync/,
  );
  assert.match(faq, /A cloud provider can receive your request/);
  assert.match(faq, /OpenAI, Anthropic and OpenRouter/);
  assert.match(faq, /OpenAI Chat Completions API/);
  assert.match(faq, /if your account is eligible/);
  assert.match(faq, /without buying a plan or entering an API key/);
  assert.match(faq, /Edit those same files in your usual editor/);
  assert.ok(
    faq.includes('href="/guides/create-a-workspace.html#choose-a-folder"'),
  );
  assert.match(faq, /direct connection over IMAP/);
  assert.match(faq, /Outlook/);
  assert.match(faq, /href="\/guides\/connect-an-email-account-with-imap.html"/);
  assert.doesNotMatch(
    content,
    /\b(?:paid app|subscription required|unlimited AI)\b|managed AI|free (?:local use|on (?:one|a single) device)/i,
  );
});

test("header separates page navigation from the download action", async () => {
  const messages = JSON.parse(
    await readFile(new URL("./messages.en.json", import.meta.url), "utf8"),
  );
  assert.deepEqual(menuLinks, [
    { href: "/", key: "nav.index" },
    { href: engineeringIndex, key: "nav.useCases" },
    { href: "/principles.html", key: "nav.principles" },
    { href: "/guides/", key: "nav.guides" },
    { href: "/blog/", key: "nav.blog" },
  ]);
  for (const pathname of [
    "/",
    engineeringIndex,
    engineeringPaths[1],
    "/guides/",
    "/principles.html",
    "/blog/",
    "/privacy.html",
  ]) {
    const header = renderHeader(messages, { home: pathname === "/", pathname });
    const navs = [...header.matchAll(/<nav\b[\s\S]*?<\/nav>/g)].map(
      (match) => match[0],
    );
    assert.equal(navs.length, 2);
    for (const nav of navs) {
      assert.match(nav, /<ul class="site-links"><li><a href="\/"/);
      assert.deepEqual(
        Array.from(
          nav.matchAll(/<a href="([^"]+)"[^>]*>([^<]+)<\/a>/g),
          (m) => [m[1], m[2]],
        ),
        menuLinks.map(({ href, key }) => [href, messages[key]]),
      );
      assert.equal(
        nav.includes(`href="${engineeringIndex}" aria-current="location"`),
        pathname === engineeringPaths[1],
      );
      assert.match(
        nav,
        /<a href="\/principles\.html"(?: aria-current="page")?>Principles<\/a>/,
      );
      assert.doesNotMatch(nav, /href="https?:\/\//);
      for (const { href } of menuLinks) {
        assert.equal(
          nav.includes(`href="${href}" aria-current="page"`),
          pathname === href,
        );
      }
      assert.doesNotMatch(nav, /href="(?:\/)?#/);
    }
    assert.ok(
      header.includes(
        `class="nav-action" href="${pathname === "/" ? "" : "/"}#download"`,
      ),
    );
    assert.match(header, /<a class="wordmark" href="\/"/);
    assert.match(header, /<summary><span class="menu-open-label">Menu<\/span>/);
    assert.match(header, /class="menu-close-label">Close<\/span>/);
  }
});

test("birthday capture agrees with its source material", async () => {
  const fixture = JSON.parse(
    await readFile(
      new URL("./media/birthday-fixture.json", import.meta.url),
      "utf8",
    ),
  );
  const messages = JSON.parse(
    await readFile(new URL("./messages.en.json", import.meta.url), "utf8"),
  );
  const normalize = (text) => text.replace(/\s+/g, " ").trim();
  assert.equal(fixture.reply.subject, `Re: ${fixture.sources[0].subject}`);
  assert.ok(
    fixture.documents.some(
      (document) => document.filename === fixture.reply.attachment,
    ),
  );
  assert.equal(fixture.reply.status, "draft saved");
  assert.equal(fixture.reply.sent, false);
  assert.ok(
    normalize(fixture.response).includes(normalize(fixture.reply.body)),
  );
  assert.equal(fixture.calendar.status, "created");
  assert.deepEqual(fixture.calendar.guests, []);
  assert.equal(fixture.calendar.invitationsSent, false);
  const confirmation = fixture.sources.find(
    (source) => source.id === "handover-confirmation",
  );
  for (const value of [
    fixture.calendar.start,
    fixture.calendar.end,
    fixture.calendar.location,
  ])
    assert.ok(confirmation.content.includes(value));
  assert.match(fixture.response, /Gmail/);
  assert.match(fixture.response, /Google Calendar/);
  for (const value of ["24 guests", "4 vegetarian", "2 vegan"]) {
    assert.ok(fixture.reply.body.includes(value), value);
    assert.ok(
      fixture.files.some((file) => file.content.includes(value)),
      value,
    );
  }
  const runningOrder = fixture.documents.find(
    (document) => document.filename === fixture.reply.attachment,
  );
  for (const value of ["19:00", "20:30"]) {
    assert.ok(fixture.reply.body.includes(value), value);
    assert.ok(runningOrder.page.includes(value), value);
  }
  assert.doesNotMatch(
    JSON.stringify({ fixture, messages }),
    /garden talk|neighborhood.garden|growing.guide|I keep reorganizing|The folders can wait/i,
  );
});

test("app screenshots match the capture manifest and image budget", async () => {
  const base = new URL("./media/", import.meta.url);
  const manifest = JSON.parse(
    await readFile(new URL("manifest.json", base), "utf8"),
  );
  assert.equal(manifest.source, "client/app");
  assert.equal(manifest.syntheticData, true);
  assert.equal(manifest.language, "en");
  assert.equal(manifest.fixture.file, "birthday-fixture.json");
  assert.match(
    manifest.captures.engineeringRadar.archiveSha256,
    /^[a-f0-9]{64}$/,
  );
  for (const [prefix, count, budget] of [
    ["", 12, 768 * 1024],
    ["engineering-radar/", 24, 2 * 1024 * 1024],
  ]) {
    const images = manifest.images.filter(
      (image) => (image.capture === "engineeringRadar") === Boolean(prefix),
    );
    const files = await readdir(new URL(prefix, base));
    assert.equal(images.length, count);
    assert.deepEqual(
      images.map((image) => image.file).sort(),
      files
        .filter((file) => file.endsWith(".webp"))
        .map((file) => prefix + file)
        .sort(),
    );
    assert.ok(images.reduce((sum, image) => sum + image.bytes, 0) < budget);
  }
  const fixture = await readFile(new URL(manifest.fixture.file, base));
  assert.equal(
    createHash("sha256").update(fixture).digest("hex"),
    manifest.fixture.sha256,
  );
  for (const image of manifest.images) {
    const bytes = await readFile(new URL(image.file, base));
    assert.equal(bytes.length, image.bytes, image.file);
    assert.equal(
      createHash("sha256").update(bytes).digest("hex"),
      image.sha256,
      image.file,
    );
    const capture = manifest.captures[image.capture ?? image.platform];
    assert.ok(capture, image.file);
    // Lossless WebP packs width−1 and height−1 into consecutive 14-bit fields.
    assert.equal(bytes.toString("ascii", 12, 16), "VP8L");
    const dimensions = bytes.readUInt32LE(21);
    assert.equal(image.width, (dimensions & 0x3fff) + 1, image.file);
    assert.equal(image.height, ((dimensions >>> 14) & 0x3fff) + 1, image.file);
    if (capture.width) {
      assert.equal(image.width, capture.width * capture.scale);
      assert.equal(image.height, capture.height * capture.scale);
    }
  }
  assert.equal(
    await readFile(new URL("provider-icons-license.txt", base), "utf8"),
    await readFile(
      new URL(
        "../client/app/src/ai/assets/providers/LICENSE.txt",
        import.meta.url,
      ),
      "utf8",
    ),
  );
});

test("static build removes retired pages and assets from reused output", async () => {
  const destination = await mkdtemp(join(tmpdir(), "situate-website-build-"));
  try {
    for (const name of ["system", "retrieve", "momentum"]) {
      await mkdir(join(destination, name));
      await writeFile(join(destination, name, "index.html"), "old page");
    }
    await writeFile(join(destination, "hub.css"), "old styles");
    await build(destination);
    const content = await readFile(join(destination, "index.html"), "utf8");
    assert.ok(!content.includes("{{"));
    assert.ok(content.includes("An AI agent that"));
    assert.ok(content.includes('class="hero"'));
    assert.deepEqual((await readdir(join(destination, "examples"))).sort(), [
      "engineering-radar.zip",
      "website.txt",
      "weekend-plans.txt",
      "workshop.txt",
    ]);
    const files = await readdir(destination);
    for (const absent of [
      "messages.en.json",
      "meeting-demo.mjs",
      "today.mjs",
      "hiking-dashboard.mjs",
      "hub.css",
      "system",
      "retrieve",
      "momentum",
    ])
      assert.ok(!files.includes(absent), absent);
    for (const match of content.matchAll(
      /(?:src|href)="(\/design\/brand\/[^"#]+)"/g,
    ))
      assert.ok(
        (await readFile(join(destination, match[1]))).length > 0,
        match[1],
      );
    const source = new URL("./media/manifest.json", import.meta.url);
    const manifest = JSON.parse(await readFile(source, "utf8"));
    for (const image of manifest.images) {
      const bytes = await readFile(join(destination, "media", image.file));
      assert.equal(
        createHash("sha256").update(bytes).digest("hex"),
        image.sha256,
      );
      assert.equal(bytes.length, image.bytes);
    }
    for (const folder of ["platforms", "services"]) {
      const { assets } = JSON.parse(
        await readFile(
          new URL(`./media/${folder}/provenance.json`, import.meta.url),
          "utf8",
        ),
      );
      const directory = join(destination, "media", folder);
      for (const asset of assets) {
        const bytes = await readFile(join(directory, asset.file));
        assert.equal(
          createHash("sha256").update(bytes).digest("hex"),
          asset.sha256,
          asset.file,
        );
      }
      assert.deepEqual(
        (await readdir(directory)).sort(),
        assets.map((asset) => asset.file).sort(),
      );
    }
    const mediaFiles = await readdir(join(destination, "media"));
    assert.ok(!mediaFiles.some((file) => file.endsWith(".json")));
    assert.match(
      await readFile(
        join(destination, "media/provider-icons-license.txt"),
        "utf8",
      ),
      /MIT License/,
    );
    const retired = [
      "product.html",
      "product.css",
      "media/delivery-reply.webp",
      "examples/accountant.txt",
      "examples/leipzig.txt",
      "media/accountant-trips.webp",
      "media/accountant-tasks.webp",
    ];
    for (const file of retired)
      await writeFile(join(destination, file), "old asset");
    await build(destination);
    for (const file of retired)
      await assert.rejects(readFile(join(destination, file)), {
        code: "ENOENT",
      });
    assert.equal(
      await readFile(join(destination, "index.html"), "utf8"),
      content,
    );
  } finally {
    await rm(destination, { recursive: true, force: true });
  }
});

test("built preview serves the generated files and excludes sources and escaping symlinks", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "situate-built-preview-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const output = join(directory, "dist");
  await build(output);
  await writeFile(join(directory, "outside.html"), "private");
  await symlink(join(directory, "outside.html"), join(output, "escape.html"));
  await symlink("principles.html", join(output, "tour.html"));
  await link(join(directory, "outside.html"), join(output, "linked.html"));
  await writeFile(join(output, "draft notes.css"), "/* sample */");
  await writeFile(join(output, ".env"), "not public");
  await writeFile(join(output, "messages.en.json"), "{}");
  const server = createBuildServer(output);
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(
    () =>
      new Promise((done) => {
        server.close(done);
      }),
  );
  const origin = `http://127.0.0.1:${server.address().port}`;
  for (const file of [
    "index.html",
    "tour.html",
    "blog/index.html",
    "blog/styles.css",
    "use-cases/software-engineers/index.html",
    "use-cases/software-engineers/review.css",
    "use-cases/software-engineers/pull-request-reviews.html",
    "principles.html",
    "principles.css",
    "hero.js",
    "hero.css",
    "meeting-demo.css",
    "today.css",
    "meeting-demo.js",
    "plugin-examples.css",
    "briefing.js",
    "travel-story.css",
    "travel-story.js",
    "examples/weekend-plans.txt",
    "legal-notice.html",
    "privacy.html",
    "components.css",
    "navigation.js",
    "platform-waitlist.js",
    "download.js",
    "legal/styles.css",
    "design/brand/assets/wordmark.svg",
    "media/provider-icons-license.txt",
  ]) {
    const response = await fetch(`${origin}/${file}`);
    assert.equal(response.status, 200, file);
    assert.equal(
      await response.text(),
      await readFile(join(output, file), "utf8"),
    );
  }
  assert.equal(
    await (await fetch(origin)).text(),
    await readFile(join(output, "index.html"), "utf8"),
  );
  const engineers = await fetch(origin + engineeringIndex.slice(0, -1), {
    redirect: "manual",
  });
  assert.equal(engineers.status, 308);
  assert.equal(engineers.headers.get("location"), engineeringIndex);
  const oldPage = await fetch(origin + "/product.html", { redirect: "manual" });
  assert.equal(oldPage.status, 308);
  assert.equal(oldPage.headers.get("location"), "/");
  for (const path of [
    "/product.css",
    "/media/delivery-reply.webp",
    "/.env",
    "/messages.en.json",
    "/site.mjs",
    "/blog/authors.en.json",
    `/blog/posts/${blog.posts[0].slug}.en.md`,
    "/legal/review.md",
    "/escape.html",
    "/linked.html",
    "/draft%20notes.css",
    "/%2e%2e%2foutside.html",
    "/%2e%2e%5coutside.html",
    "/media/",
  ]) {
    assert.equal((await fetch(origin + path)).status, 404, path);
  }
  assert.equal((await fetch(`${origin}/%ZZ`)).status, 400);
  assert.equal((await fetch(origin, { method: "POST" })).status, 405);
  const head = await fetch(origin, { method: "HEAD" });
  assert.equal(head.status, 200);
  assert.equal(await head.text(), "");
});

test(
  "build-and-serve CLI announces a ready ephemeral server and stops on SIGTERM",
  { timeout: 15000 },
  async (t) => {
    const child = spawn(
      process.execPath,
      [
        fileURLToPath(new URL("./site.mjs", import.meta.url)),
        "--build",
        "--serve",
      ],
      {
        env: { ...process.env, PORT: "invalid" },
        stdio: ["ignore", "pipe", "pipe"],
      },
    );
    const closed = once(child, "close");
    t.after(async () => {
      if (child.exitCode === null && child.signalCode === null)
        child.kill("SIGTERM");
      await closed;
    });
    let output = "";
    const url = await new Promise((resolve, reject) => {
      child.once("error", reject);
      child.once("close", (code) =>
        reject(new Error(`Server exited before readiness: ${code}: ${output}`)),
      );
      child.stderr.on("data", (data) => {
        output += data;
      });
      child.stdout.on("data", (data) => {
        output += data;
        const match = output.match(
          /Website preview: (http:\/\/127\.0\.0\.1:\d+\/)\n/,
        );
        if (match) resolve(match[1]);
      });
    });
    assert.equal((await fetch(url)).status, 200);
    assert.match(
      await (await fetch(new URL("privacy.html", url))).text(),
      /Privacy notice/,
    );
    child.kill("SIGTERM");
    const [code, signal] = await closed;
    assert.equal(code, 0);
    assert.equal(signal, null);
    await assert.rejects(fetch(url));
  },
);

test("failed builds never announce a website server", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "situate-failed-build-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  await copyWebsiteBuilder(directory);
  const result = spawnSync(
    process.execPath,
    [await realpath(join(directory, "website/site.mjs")), "--build", "--serve"],
    { encoding: "utf8", timeout: 5000 },
  );
  assert.equal(result.error, undefined);
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /ENOENT/);
  assert.doesNotMatch(result.stdout, /Website preview:/);
});

test("legal fixtures use only the two catalogs contained in the selected directory", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "situate-legal-fixture-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const fixture = join(directory, "fixture");
  await mkdir(fixture);
  await writeFile(join(fixture, "pages.json"), '[{"path":"/privacy.html"}]');
  await writeFile(join(fixture, "messages.en.json"), '{"test.title":"Sample"}');
  const content = await legalContent(fixture);
  assert.deepEqual(content.pages, [{ path: "/privacy.html" }]);
  assert.equal(content.messages["test.title"], "Sample");

  for (const [name, bytes] of [
    ["pages.json", "[]"],
    ["messages.en.json", "{}"],
  ]) {
    await writeFile(join(directory, name), bytes);
    await rm(join(fixture, name));
    await symlink(join(directory, name), join(fixture, name));
    await assert.rejects(legalContent(fixture), { code: "ENOENT" });
    await rm(join(fixture, name));
    await writeFile(join(fixture, name), bytes);
  }
});

test("build refuses destinations containing or inside repository sources, including aliases", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "situate-build-alias-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const root = fileURLToPath(new URL("./", import.meta.url));
  const alias = join(directory, "source");
  await symlink(root, alias, "dir");
  for (const destination of [
    root,
    resolve(root, ".."),
    resolve(root, "media"),
    resolve(root, "../design"),
    alias,
    join(alias, "new-output"),
  ])
    await assert.rejects(
      build(destination, { analyticsToken: "" }),
      /must not contain or overwrite repository source files/,
    );
});

test("build rejects linked output entries before installing files and cleans staging", async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "situate-build-links-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const output = join(directory, "output");
  const unrelated = join(directory, "unrelated");
  await mkdir(output);
  await mkdir(unrelated);
  const sample = join(unrelated, "sample.css");
  await writeFile(sample, "sample");
  await writeFile(join(output, "index.html"), "previous build");

  for (const [name, target, error] of [
    ["legal", unrelated, /requires a real directory/],
    ["examples", unrelated, /requires a real directory/],
    ["use-cases", unrelated, /requires a real directory/],
    ["media", unrelated, /requires a real directory/],
    ["styles.css", sample, /requires a regular file/],
  ]) {
    const entry = join(output, name);
    await symlink(target, entry);
    await assert.rejects(build(output, { analyticsToken: "" }), error);
    assert.deepEqual(
      (await readdir(output)).sort(),
      ["index.html", name].sort(),
    );
    assert.deepEqual(await readdir(unrelated), ["sample.css"]);
    assert.equal(
      await readFile(join(output, "index.html"), "utf8"),
      "previous build",
    );
    await rm(entry);
  }

  await link(sample, join(output, "styles.css"));
  await symlink(unrelated, join(output, "system"), "dir");
  await build(output, { analyticsToken: "" });
  assert.equal(await readFile(sample, "utf8"), "sample");
  assert.notEqual(await readFile(join(output, "styles.css"), "utf8"), "sample");
  assert.ok(!(await readdir(output)).some((name) => name.startsWith(".")));
  assert.ok(!(await readdir(output)).includes("system"));
});
