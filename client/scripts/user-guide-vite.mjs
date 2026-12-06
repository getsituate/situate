import appLinks from "../app/src/user-guide/app-links.json" with { type: "json" };
import { compileUserGuide } from "./user-guide.mjs";

const directory = "user-guide/";
const mediaTypes = {
  jpg: "image/jpeg",
  png: "image/png",
  webp: "image/webp",
};

export function userGuidePlugin(compile = compileUserGuide, links = appLinks) {
  const files = new Map();
  return {
    name: "user-guide",
    async config() {
      const { chapters, featured, articles, assets } = await compile();
      for (const [key, { article, section }] of Object.entries(links)) {
        const target = articles.find(({ id }) => id === article);
        if (!target)
          throw new Error(
            `Handbook link "${key}": missing article "${article}".`,
          );
        if (
          section !== undefined &&
          !target.sections.some(({ id }) => id === section)
        )
          throw new Error(
            `Handbook link "${key}": missing section "${article}#${section}".`,
          );
      }
      files.clear();
      const rewriteMedia = (article) => ({
        ...article,
        html: article.html.replaceAll(
          /(<img\b(?:[^">]|"[^"]*")*?\ssrc=")assets\//g,
          `$1/${directory}assets/`,
        ),
      });
      const data = {
        chapters,
        featured,
        articles: articles.map((article) => ({
          ...rewriteMedia(article),
          ...(article.translations?.de && {
            translations: { de: rewriteMedia(article.translations.de) },
          }),
        })),
      };
      files.set(`${directory}content.json`, {
        source: JSON.stringify(data),
        type: "application/json; charset=utf-8",
      });
      for (const [path, source] of assets) {
        const match = /^assets\/[a-z\d][a-z\d-]*\.(jpg|png|webp)$/.exec(path);
        const type = match && mediaTypes[match[1]];
        if (!type)
          throw new Error(`Unsupported user guide media path: ${path}`);
        files.set(directory + path, { source, type });
      }
    },
    configureServer(server) {
      server.middlewares.use((request, response, next) => {
        if (request.method !== "GET" && request.method !== "HEAD")
          return next();
        const path = request.url?.split("?", 1)[0].slice(1);
        const file = files.get(path);
        if (!file) return next();
        response.setHeader("Content-Type", file.type);
        response.end(request.method === "HEAD" ? undefined : file.source);
      });
    },
    generateBundle() {
      let bytes = 0;
      for (const [fileName, { source }] of files) {
        bytes += Buffer.byteLength(source);
        this.emitFile({ type: "asset", fileName, source });
      }
      this.info(`User guide content and media: ${bytes} bytes`);
    },
  };
}
