import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { build } from "vite";
import { expect, test, vi } from "vitest";
import { userGuidePlugin } from "../../../scripts/user-guide-vite.mjs";

const { compile } = vi.hoisted(() => ({ compile: vi.fn() }));
vi.mock("../../../scripts/user-guide.mjs", () => ({
  compileUserGuide: compile,
}));

async function bundle() {
  const root = await mkdtemp(join(tmpdir(), "situate-guide-build-"));
  try {
    const entry = join(root, "main.js");
    await writeFile(
      entry,
      `export const entry = import.meta.env.SITUATE_GUIDE_CONNECTION_HELP;`,
    );
    const result = await build({
      root,
      configFile: false,
      logLevel: "silent",
      plugins: [userGuidePlugin()],
      build: { lib: { entry, formats: ["es"] }, write: false, minify: false },
    });
    return (Array.isArray(result) ? result : [result]).flatMap((output) =>
      "output" in output ? output.output : [],
    );
  } finally {
    await rm(root, { recursive: true, force: true });
  }
}

test("packages the guide without advertising an unavailable help section", async () => {
  compile.mockResolvedValue({
    chapters: [],
    articles: [{ id: "intro", html: "<p>Guide fragment</p>", sections: [] }],
    featured: [],
    assets: new Map(),
  });
  const output = await bundle();
  expect(compile).toHaveBeenCalledWith();
  expect(output.map(({ fileName }) => fileName)).toContain(
    "user-guide/content.json",
  );
  expect(output.find((file) => file.type === "chunk")?.code).toContain(
    "= false",
  );
});

test("packages translated fragments and local media separately from startup JavaScript", async () => {
  const html =
    '<p>Guide fragment</p><img alt="See > here" src="assets/map.png">';
  const id = "connect-an-ai-provider";
  const sections = [
    { id: "connection-troubleshooting", title: "Troubleshooting" },
  ];
  const article = {
    title: "Connection",
    summary: "Connect",
    html,
    sections,
    lang: "en",
  };
  const translated = { ...article, title: "Verbindung", lang: "de" };
  const source = Buffer.from([1, 2, 3]);
  compile.mockResolvedValue({
    featured: [id],
    chapters: [],
    articles: [{ id, ...article, translations: { de: translated } }],
    assets: new Map([["assets/map.png", source]]),
  });
  const output = await bundle();
  const content = output.find(
    (file) => file.fileName === "user-guide/content.json",
  );
  const asset = output.find(
    (file) => file.fileName === "user-guide/assets/map.png",
  );
  const code = output.find((file) => file.type === "chunk")?.code;
  expect(code).toContain("= true");
  expect(code).not.toContain("Guide fragment");
  expect(asset?.type === "asset" && [...asset.source]).toEqual([1, 2, 3]);
  expect(content?.type).toBe("asset");
  const data = JSON.parse(
    content?.type === "asset" ? String(content.source) : "null",
  );
  const appHtml =
    '<p>Guide fragment</p><img alt="See > here" src="/user-guide/assets/map.png">';
  expect(data.articles).toEqual([
    {
      id,
      ...article,
      html: appHtml,
      translations: { de: { ...translated, html: appHtml } },
    },
  ]);
});
