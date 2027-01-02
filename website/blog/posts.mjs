import { createRequire } from "node:module";

const require = createRequire(
  new URL("../../client/package.json", import.meta.url),
);
const fields = ["title", "author", "date", "description", "cover", "coverAlt"];

function hasArticleText(node) {
  if (node.nodeName === "#text") return node.value.trim().length > 0;
  if (
    ["style", "script", "template"].includes(node.tagName) ||
    node.attrs?.some(({ name }) => name === "hidden")
  )
    return false;
  return node.childNodes?.some(hasArticleText);
}

export function parsePost(file, source) {
  const match = /^---\r?\n([\s\S]*?)\r?\n---(?:\r?\n|$)/.exec(source);
  if (!match) throw new Error(`${file}: missing YAML front matter`);

  const { parse } = require("yaml");
  const { marked } = require("marked");
  let metadata;
  try {
    metadata = parse(match[1], { maxAliasCount: 0 });
  } catch (error) {
    throw new Error(`${file}: ${error.message}`, { cause: error });
  }
  for (const key of Object.keys(metadata ?? {})) {
    if (!fields.includes(key)) throw new Error(`${file}: unknown field ${key}`);
  }
  for (const key of fields) {
    if (typeof metadata?.[key] !== "string" || !metadata[key].trim())
      throw new Error(`${file}: missing or invalid ${key}`);
    metadata[key] = metadata[key].trim();
  }
  const { parseFragment } = require("parse5");
  const body = marked.parse(source.slice(match[0].length));
  if (!hasArticleText(parseFragment(body)))
    throw new Error(`${file}: missing article text`);
  return { ...metadata, slug: file.slice(0, -".en.md".length), body };
}
