import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import languages from "../packages/localization/locales.json" with { type: "json" };
import { compileGuideDirectory, compileUserGuide } from "./user-guide.mjs";

const article =
  "= Workspace\n:description: Choose a folder.\n\n[[choose-a-folder]]\n== Choose a folder\n\n";
const catalog = {
  chapters: [
    {
      id: "setup",
      title: "Set up",
      groups: [
        { id: "workspaces", title: "Workspaces", articles: ["workspace"] },
      ],
    },
  ],
  featured: ["workspace"],
};

function guide(t, body, config = catalog) {
  const root = mkdtempSync(join(tmpdir(), "situate-guide-contract-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const write = (file, contents) => writeFileSync(join(root, file), contents);
  write("catalog.json", JSON.stringify(config));
  mkdirSync(join(root, "articles"));
  write("articles/workspace.adoc", article + body);
  return { root, write };
}

test("the default corpus contains the real workspace setup guide", async () => {
  const { articles, featured } = await compileUserGuide();
  const article = articles.find(({ id }) => id === "create-a-workspace");
  assert.equal(article?.title, "Set up your first workspace");
  assert.match(article.html, /id="connect-ai"/);
  assert.ok(featured.includes("create-a-workspace"));
});

test("the bundled guide has articles and topic labels in every app language", async () => {
  const { articles, chapters } = await compileUserGuide();
  assert.equal(languages.source, "en");
  assert.ok(languages.locales.includes("en"), "English is required");
  assert.ok(languages.locales.includes("de"), "German is required");
  for (const lang of languages.locales) {
    if (lang === languages.source) continue;
    for (const article of articles) {
      const translation = article.translations?.[lang];
      const file = `${lang}/${article.id}.adoc`;
      assert.equal(
        translation?.lang,
        lang,
        `Missing guide translation: ${file}`,
      );
      assert.ok(translation.title.trim(), `Missing title: ${file}`);
      assert.ok(translation.summary.trim(), `Missing description: ${file}`);
      assert.ok(
        translation.html !== article.html,
        `Untranslated guide body: ${file}`,
      );
    }
    for (const chapter of chapters) {
      for (const topic of [chapter, ...chapter.groups])
        assert.ok(
          topic.translations?.[lang]?.trim(),
          `Missing guide label in catalog.json: ${topic.id} (${lang})`,
        );
    }
  }
});

test("builds both languages and only the referenced local media deterministically", async (t) => {
  const { root, write } = guide(
    t,
    "image::assets/map.png[A map]\n\nSee xref:workspace.adoc#choose-a-folder[the setup steps].",
  );
  mkdirSync(join(root, "de"));
  write(
    "de/workspace.adoc",
    "= Arbeitsbereich\n:description: Wähle einen Ordner.\n\n[[choose-a-folder]]\n== Ordner auswählen\n\nÖffne den Ordner.\n",
  );
  mkdirSync(join(root, "assets"));
  const png = Buffer.from(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMBApWjN2kAAAAASUVORK5CYII=",
    "base64",
  );
  write("assets/map.png", png);
  write("assets/unused.png", png);
  const result = await compileGuideDirectory(root);
  assert.deepEqual(await compileGuideDirectory(root), result);
  assert.deepEqual([...result.assets], [["assets/map.png", png]]);
  assert.match(
    result.articles[0].html,
    /<img src="assets\/map.png" alt="A map">/,
  );
  assert.match(
    result.articles[0].html,
    /href="workspace.html#choose-a-folder"/,
  );
  assert.equal(result.articles[0].translations.de.title, "Arbeitsbereich");
  assert.equal(result.articles[0].translations.de.lang, "de");
});

test("guide tips and notes keep localized labels and content without a layout table", async (t) => {
  const { root, write } = guide(
    t,
    [
      "TIP: Use *Recommended* when it’s available. See xref:workspace.adoc#choose-a-folder[the setup steps].",
      "[NOTE]\n.About test messages\n====\nStart with a short message.\n\nCheck for a reply.\n====",
    ].join("\n\n"),
  );
  mkdirSync(join(root, "de"));
  write(
    "de/workspace.adoc",
    [
      "= Arbeitsbereich\n:description: Wähle einen Ordner.\n\n[[choose-a-folder]]\n== Ordner auswählen",
      "TIP: Wähle einen Ordner.",
      "NOTE: Du kannst einen vorhandenen Ordner öffnen.",
    ].join("\n\n"),
  );
  const {
    articles: [workspace],
  } = await compileGuideDirectory(root);
  for (const [html, tip, note] of [
    [workspace.html, "Tip", "Note"],
    [workspace.translations.de.html, "Tipp", "Hinweis"],
  ]) {
    assert.match(
      html,
      new RegExp(
        `admonitionblock tip"><div class="guide-callout-label">\\s*<div class="title">${tip}</div>`,
      ),
    );
    assert.match(
      html,
      new RegExp(
        `admonitionblock note"><div class="guide-callout-label">\\s*<div class="title">${note}</div>`,
      ),
    );
    assert.doesNotMatch(html, /<table/);
  }
  assert.match(workspace.html, /<strong>Recommended<\/strong>/);
  assert.match(workspace.html, /href="workspace.html#choose-a-folder"/);
  assert.match(workspace.html, /<div class="title">About test messages<\/div>/);
  assert.match(workspace.html, /<p>Check for a reply\.<\/p>/);
});

test("keeps an approved external reference in the rendered guide", async (t) => {
  const { root } = guide(
    t,
    "https://www.anthropic.com/legal/consumer-terms[Anthropic’s Consumer Terms of Service]",
  );
  const { articles } = await compileGuideDirectory(root);
  assert.match(
    articles[0].html,
    /<a href="https:\/\/www\.anthropic\.com\/legal\/consumer-terms">Anthropic’s Consumer Terms of Service<\/a>/,
  );
});

test("renders table captions, highlighted text, language-tagged code, and literal input", async (t) => {
  const { root } = guide(
    t,
    [
      "Look for the #matching folder#.",
      '[options="header"]\n.Folder choices\n|===\n|Location |Use\n|Local folder |Notes\n|===',
      "[source,markdown]\n----\n- One idea\n----",
      "[.guide-input]\n.Example message\n....\nKeep `file.md` unchanged.\nWrite the result in two lines.\n....",
    ].join("\n\n"),
  );
  const {
    articles: [workspace],
  } = await compileGuideDirectory(root);
  assert.match(workspace.html, /<mark>matching folder<\/mark>/);
  assert.match(
    workspace.html,
    /<caption class="title">Table 1\. Folder choices<\/caption>/,
  );
  assert.match(
    workspace.html,
    /<code class="language-markdown" data-lang="markdown">- One idea<\/code>/,
  );
  assert.match(workspace.html, /class="literalblock guide-input"/);
  assert.match(
    workspace.html,
    /<pre>Keep `file\.md` unchanged\.\nWrite the result in two lines\.<\/pre>/,
  );
});

for (const [name, source, error] of [
  [
    "language metadata outside code",
    '++++\n<span data-lang="markdown">Sample</span>\n++++',
    /Invalid guide HTML attribute: <span> data-lang/,
  ],
  [
    "invalid code language metadata",
    '++++\n<code data-lang="markdown example">Sample</code>\n++++',
    /Invalid guide HTML attribute: <code> data-lang/,
  ],
  [
    "missing local image",
    "image::assets/missing.png[Map]",
    /Missing guide media/,
  ],
  [
    "remote image",
    "image::https://example.invalid/map.png[Map]",
    /Invalid guide HTML attribute: <img> src/,
  ],
  [
    "remote include",
    "include::https://example.invalid/file.adoc[]",
    /includes are not supported/,
  ],
  [
    "indented include after blank lines",
    "Choose a workspace.\r\n\r\n  \tinclude::local.adoc[]",
    /includes are not supported/,
  ],
  [
    "script",
    "++++\n<script>alert(1)</script>\n++++",
    /Invalid guide HTML element: script/,
  ],
  [
    "event handler",
    '++++\n<p onmouseover="alert(1)">Open</p>\n++++',
    /Invalid guide HTML attribute: <p> onmouseover/,
  ],
  [
    "link outside the handbook",
    '+++<a href="../private.html">Open</a>+++',
    /Invalid guide HTML attribute: <a> href/,
  ],
  [
    "unapproved external link",
    "https://www.anthropic.com/legal/commercial-terms[Open]",
    /Invalid guide HTML attribute: <a> href/,
  ],
  [
    "non-web link",
    '+++<a href="my-app://action">Open</a>+++',
    /Invalid guide HTML attribute: <a> href/,
  ],
  [
    "missing anchor",
    "xref:workspace.adoc#missing[Open]",
    /Invalid guide link.*#missing/,
  ],
  [
    "implicit section ID",
    "== Another heading\n\nRead on.",
    /Every section requires an explicit ID/,
  ],
]) {
  test(`rejects ${name} in a publishable guide`, async (t) => {
    const { root } = guide(t, source);
    await assert.rejects(compileGuideDirectory(root), error);
  });
}

test("rejects duplicate IDs and an empty catalog", async (t) => {
  const duplicated = structuredClone(catalog);
  duplicated.chapters[0].groups[0].articles.push("workspace");
  await assert.rejects(
    compileGuideDirectory(guide(t, "Open the folder.", duplicated).root),
    /list every article exactly once/,
  );
  await assert.rejects(
    compileGuideDirectory(
      guide(t, "Open the folder.", { chapters: [], featured: [] }).root,
    ),
    /cannot be empty/,
  );
});
