import { mkdirSync, writeFileSync } from "node:fs";
import { fileURLToPath, pathToFileURL } from "node:url";
import {
  compileGuideDirectory,
  compileUserGuide,
} from "../../client/scripts/user-guide.mjs";
import externalLinks from "../../client/app/src/user-guide/content/external-links.json" with { type: "json" };

function withEmbeddedImages(articles, assets) {
  return articles.map((article) => ({
    ...article,
    html: article.html.replace(
      /(<img\b[^>]*?\bsrc=")(assets\/[a-z\d][a-z\d-]*\.(png|webp|jpg))"/g,
      (_, prefix, path, extension) => {
        const mime = extension === "jpg" ? "jpeg" : extension;
        return `${prefix}data:image/${mime};base64,${assets.get(path).toString("base64")}"`;
      },
    ),
  }));
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  if (process.argv[2] !== "--workshop")
    throw new Error("Usage: node docs/user-manual/render.mjs --workshop");
  const destination = new URL(
    "../../client/workshop/src/user-guide/generated/",
    import.meta.url,
  );
  const [manual, sample] = await Promise.all([
    compileUserGuide(),
    compileGuideDirectory(
      fileURLToPath(
        new URL(
          "../../client/workshop/src/user-guide/formatting/",
          import.meta.url,
        ),
      ),
    ),
  ]);
  mkdirSync(destination, { recursive: true });
  writeFileSync(
    new URL("manual.json", destination),
    JSON.stringify({
      chapters: [...manual.chapters, ...sample.chapters],
      featured: manual.featured,
      articles: [
        ...withEmbeddedImages(manual.articles, manual.assets),
        ...withEmbeddedImages(sample.articles, sample.assets),
      ],
      externalLinks,
    }),
  );
}
