import { compileUserGuide } from "./user-guide.mjs";

const directory = "user-guide/";
const mediaTypes = {
  jpg: "image/jpeg",
  png: "image/png",
  webp: "image/webp",
};

export function userGuidePlugin(compile = compileUserGuide) {
  const files = new Map();
  return {
    name: "user-guide",
    async config() {
      const { chapters, featured, articles, assets } = await compile();
      const troubleshooting = articles
        .find(({ id }) => id === "connect-an-ai-provider")
        ?.sections.some(({ id }) => id === "connection-troubleshooting");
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
      return {
        define: {
          "import.meta.env.SITUATE_GUIDE_CONNECTION_HELP":
            JSON.stringify(!!troubleshooting),
        },
      };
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
