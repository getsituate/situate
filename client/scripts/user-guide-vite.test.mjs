import assert from "node:assert/strict";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { build } from "vite";
import { userGuidePlugin } from "./user-guide-vite.mjs";

const links = {
  intro: { article: "intro" },
  setup: { article: "intro", section: "setup" },
};

async function bundle(guide, appLinks) {
  const root = await mkdtemp(join(tmpdir(), "situate-guide-build-"));
  try {
    const entry = join(root, "main.js");
    await writeFile(entry, `export const entry = "Application entry";`);
    const result = await build({
      root,
      configFile: false,
      logLevel: "silent",
      plugins: [userGuidePlugin(async () => guide, appLinks)],
      build: { lib: { entry, formats: ["es"] }, write: false, minify: false },
    });
    return (Array.isArray(result) ? result : [result]).flatMap((output) =>
      "output" in output ? output.output : [],
    );
  } finally {
    await rm(root, { recursive: true, force: true });
  }
}

test("fails the app build when a linked article is missing", async () => {
  await assert.rejects(
    bundle(
      { chapters: [], articles: [], featured: [], assets: new Map() },
      links,
    ),
    /Handbook link "intro": missing article "intro"/,
  );
});

test("fails the app build when a linked section is missing", async () => {
  await assert.rejects(
    bundle(
      {
        chapters: [],
        articles: [
          { id: "intro", html: "<p>Guide fragment</p>", sections: [] },
        ],
        featured: [],
        assets: new Map(),
      },
      links,
    ),
    /Handbook link "setup": missing section "intro#setup"/,
  );
});

test("packages translated fragments and local media separately from startup JavaScript", async () => {
  const html =
    '<p>Guide fragment</p><img alt="See > here" src="assets/map.png">';
  const id = "intro";
  const sections = [{ id: "setup", title: "Setup" }];
  const article = {
    title: "Connection",
    summary: "Connect",
    html,
    sections,
    lang: "en",
  };
  const translated = { ...article, title: "Verbindung", lang: "de" };
  const source = Buffer.from([1, 2, 3]);
  const output = await bundle(
    {
      featured: [id],
      chapters: [],
      articles: [{ id, ...article, translations: { de: translated } }],
      assets: new Map([["assets/map.png", source]]),
    },
    links,
  );
  const content = output.find(
    (file) => file.fileName === "user-guide/content.json",
  );
  const asset = output.find(
    (file) => file.fileName === "user-guide/assets/map.png",
  );
  const code = output.find((file) => file.type === "chunk")?.code;
  assert.doesNotMatch(code, /Guide fragment/);
  assert.equal(asset?.type, "asset");
  assert.deepEqual([...asset.source], [1, 2, 3]);
  assert.equal(content?.type, "asset");
  const data = JSON.parse(String(content.source));
  const appHtml =
    '<p>Guide fragment</p><img alt="See > here" src="/user-guide/assets/map.png">';
  assert.deepEqual(data.articles, [
    {
      id,
      ...article,
      html: appHtml,
      translations: { de: { ...translated, html: appHtml } },
    },
  ]);
});
