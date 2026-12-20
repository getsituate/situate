import assert from "node:assert/strict";
import { lstatSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import deMessages from "../packages/localization/src/catalogs/de.json" with { type: "json" };
import enMessages from "../packages/localization/src/catalogs/en.json" with { type: "json" };
import approvedExternalLinks from "../app/src/user-guide/content/external-links.json" with { type: "json" };

const guideMessages = { de: deMessages, en: enMessages };
const calloutKinds = ["note", "tip", "important", "caution", "warning"];
const key = /^[a-z][a-z\d-]*$/;
const link = /^(?:([a-z][a-z\d-]*)\.html)?(?:#([a-z][a-z\d-]*))?$/;
const image = /^assets\/[a-z\d][a-z\d-]*\.(?:png|webp|jpg)$/;
const htmlNamespace = "http://www.w3.org/1999/xhtml";
const elements = new Set(
  "a blockquote br caption code col colgroup dd div dl dt em h2 h3 h4 h5 h6 hr img kbd li mark ol p pre span strong sub sup table tbody td th thead tfoot tr ul".split(
    " ",
  ),
);

function directory(path) {
  const info = lstatSync(path, { throwIfNoEntry: false });
  if (!info) return false;
  assert(info.isDirectory(), `Invalid guide directory: ${path}`);
  return true;
}

function read(path, encoding) {
  const info = lstatSync(path, { throwIfNoEntry: false });
  assert(info?.isFile(), `Missing or invalid guide file: ${path}`);
  return readFileSync(path, encoding);
}

function attributes(tag, attrs, assets, hrefs, ids) {
  const values = new Map(attrs.map(({ name, value }) => [name, value]));
  for (const { name, value, namespace } of attrs) {
    const valid =
      !namespace &&
      ((name === "class" && /^[\w -]+$/.test(value)) ||
        (name === "id" && key.test(value) && !ids.has(value)) ||
        (tag === "a" &&
          name === "href" &&
          !!value &&
          (link.test(value) || approvedExternalLinks.includes(value))) ||
        (tag === "img" &&
          (name === "alt" || (name === "src" && image.test(value)))) ||
        (tag === "code" &&
          name === "data-lang" &&
          /^[a-z\d][\w.+#-]{0,31}$/i.test(value)) ||
        (((tag === "img" && ["width", "height"].includes(name)) ||
          (tag === "ol" && name === "start") ||
          (["th", "td"].includes(tag) &&
            ["colspan", "rowspan"].includes(name))) &&
          /^[1-9]\d{0,3}$/.test(value)) ||
        (tag === "col" &&
          name === "width" &&
          /^(?:[1-9]?\d(?:\.\d+)?|100)%$/.test(value)));
    assert(valid, `Invalid guide HTML attribute: <${tag}> ${name}`);
    if (name === "id") ids.add(value);
  }
  if (tag === "img") {
    assert(
      values.has("alt") && values.has("src"),
      "Guide images need a source and alternative text.",
    );
    assets.add(values.get("src"));
  } else if (tag === "a") {
    assert(values.has("href"), "Guide links need a destination.");
    hrefs.add(values.get("href"));
  }
  return values;
}

function calloutLayout(node) {
  function children(parent) {
    return (
      parent?.childNodes.filter(
        (child) => child.nodeName !== "#text" || child.value.trim(),
      ) ?? []
    );
  }
  function only(parent, tag) {
    const [child, extra] = children(parent);
    return !extra && child?.tagName === tag && child.attrs.length === 0
      ? child
      : undefined;
  }
  // The HTML converter uses a table for visual alignment, not tabular data.
  const row = only(only(only(node, "table"), "tbody"), "tr");
  const [label, body, extra] = children(row);
  assert(
    !extra &&
      [label, body].every(
        (cell, index) =>
          cell?.tagName === "td" &&
          cell.attrs.length === 1 &&
          cell.attrs[0].name === "class" &&
          cell.attrs[0].value === ["icon", "content"][index],
      ),
    "Invalid guide callout layout.",
  );
  for (const [cell, role] of [
    [label, "label"],
    [body, "body"],
  ]) {
    cell.nodeName = cell.tagName = "div";
    cell.attrs[0].value = `guide-callout-${role}`;
    cell.parentNode = node;
  }
  node.childNodes = [label, body];
}

function validateHtml(html, parseFragment, serialize) {
  const fragment = parseFragment(html, {
    onParseError({ code }) {
      throw new Error(`Invalid guide HTML: ${code}`);
    },
  });
  const assets = new Set();
  const hrefs = new Set();
  const ids = new Set();
  const headings = [];
  function visit(node) {
    if (node.nodeName === "#text") return;
    assert(
      elements.has(node.tagName) && node.namespaceURI === htmlNamespace,
      `Invalid guide HTML element: ${node.nodeName}`,
    );
    const values = attributes(node.tagName, node.attrs, assets, hrefs, ids);
    if (node.tagName === "h2") headings.push(values.get("id"));
    for (const child of node.childNodes) visit(child);
    if (
      node.tagName === "div" &&
      values.get("class")?.split(" ").includes("admonitionblock")
    )
      calloutLayout(node);
  }
  for (const node of fragment.childNodes) visit(node);
  return { html: serialize(fragment), assets, hrefs, headings };
}

function catalogIds(chapters) {
  assert(Array.isArray(chapters), "Guide chapters must be a list.");
  const chapterIds = new Set();
  return chapters.flatMap(({ id, title, groups }) => {
    assert(
      typeof id === "string" &&
        key.test(id) &&
        !chapterIds.has(id) &&
        typeof title === "string" &&
        title.trim() &&
        Array.isArray(groups) &&
        groups.length,
      `Invalid guide chapter: ${id}`,
    );
    chapterIds.add(id);
    const groupIds = new Set();
    return groups.flatMap(({ id, title, articles }) => {
      assert(
        typeof id === "string" &&
          key.test(id) &&
          !groupIds.has(id) &&
          typeof title === "string" &&
          title.trim() &&
          Array.isArray(articles) &&
          articles.length,
        `Invalid guide group: ${id}`,
      );
      groupIds.add(id);
      return articles;
    });
  });
}

function filenames(root) {
  if (!directory(root)) return [];
  return readdirSync(root)
    .filter((file) => file.endsWith(".adoc"))
    .map((file) => file.slice(0, -5));
}

export async function compileGuideDirectory(root, { includeSync = true } = {}) {
  assert(directory(root), "Missing guide source directory.");
  const { chapters, featured } = JSON.parse(
    read(join(root, "catalog.json"), "utf8"),
  );
  const ids = catalogIds(chapters);
  const articlesRoot = join(root, "articles");
  const defaultFiles = filenames(articlesRoot);
  const translationsRoot = join(root, "de");
  const germanFiles = filenames(translationsRoot);
  assert(
    ids.length > 0 &&
      Array.isArray(featured) &&
      new Set(ids).size === ids.length &&
      ids.every((id) => typeof id === "string" && key.test(id)) &&
      defaultFiles.length === ids.length &&
      defaultFiles.every((id) => ids.includes(id)) &&
      germanFiles.every((id) => ids.includes(id)) &&
      new Set(featured).size === featured.length &&
      featured.every((id) => ids.includes(id)),
    "The guide catalog must list every article exactly once and cannot be empty.",
  );
  const assets = new Map();
  const visible = (id) => includeSync || id !== "synchronize-a-workspace";
  for (const chapter of chapters)
    for (const group of chapter.groups)
      group.articles = group.articles.filter(visible);
  const result = {
    chapters,
    featured: featured.filter(visible),
    articles: [],
    assets,
  };

  const [{ convert }, { parseFragment, serialize }] = await Promise.all([
    import("@asciidoctor/core"),
    import("parse5"),
  ]);
  const byId = new Map();
  const allLinks = [];
  async function article(id, path, lang) {
    try {
      const source = read(path, "utf8").replaceAll("\r\n", "\n");
      assert(
        !source
          .split(/[\r\n\u2028\u2029]/u)
          .some((line) => line.trimStart().startsWith("include::")),
        "Guide includes are not supported.",
      );
      const header = source.split("\n\n", 1)[0];
      const title = /^= (.+)$/m.exec(header)?.[1];
      const summary = /^:description: (.+)$/m.exec(header)?.[1];
      assert(title && summary, "An article requires a title and description.");
      const sections = [
        ...source.matchAll(/^\[\[([a-z][a-z\d-]*)\]\]\n== (.+)$/gm),
      ].map(([, id, title]) => ({ id, title }));
      const converted = await convert(source, {
        safe: "secure",
        standalone: false,
        attributes: [
          "sectids!",
          "allow-uri-read!",
          "data-uri!",
          "docinfo!",
          ...calloutKinds.map(
            (kind) =>
              `${kind}-caption=${guideMessages[lang][`userGuide.callout.${kind}`]}`,
          ),
        ],
      });
      const validated = validateHtml(converted, parseFragment, serialize);
      assert(
        sections.length &&
          JSON.stringify(validated.headings) ===
            JSON.stringify(sections.map(({ id }) => id)),
        "Every section requires an explicit ID.",
      );
      for (const asset of validated.assets) {
        assert(
          directory(join(root, "assets")),
          `Missing guide media: ${asset}`,
        );
        if (!assets.has(asset)) assets.set(asset, read(join(root, asset)));
      }
      allLinks.push({ id, hrefs: validated.hrefs });
      return { title, summary, html: validated.html, sections, lang };
    } catch (error) {
      throw new Error(`Guide ${id} (${lang}): ${error.message}`, {
        cause: error,
      });
    }
  }
  for (const id of ids.filter(visible)) {
    const english = await article(id, join(articlesRoot, `${id}.adoc`), "en");
    const entry = { id, ...english };
    if (germanFiles.includes(id)) {
      const translated = await article(
        id,
        join(translationsRoot, `${id}.adoc`),
        "de",
      );
      assert.deepEqual(
        translated.sections.map(({ id }) => id),
        english.sections.map(({ id }) => id),
        `Section IDs differ between languages: ${id}`,
      );
      entry.translations = { de: translated };
    }
    byId.set(id, entry);
    result.articles.push(entry);
  }
  for (const { id, hrefs } of allLinks) {
    for (const href of hrefs) {
      if (approvedExternalLinks.includes(href)) continue;
      const [, articleId, section] = link.exec(href);
      const target = byId.get(articleId ?? id);
      assert(
        target &&
          (!section || target.sections.some(({ id }) => id === section)),
        `Invalid guide link in ${id}: ${href}`,
      );
    }
  }
  return result;
}

export function compileUserGuide(options) {
  return compileGuideDirectory(
    fileURLToPath(new URL("../app/src/user-guide/content/", import.meta.url)),
    options,
  );
}
