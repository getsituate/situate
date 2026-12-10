import { escapeHtml } from "./components.mjs";

export const siteOrigin = "https://getsituate.com";

export function canonicalUrl(path) {
  return escapeHtml(new URL(path, siteOrigin).href);
}

export function sitemap(paths) {
  const entries = paths.map(
    (path) => `  <url><loc>${canonicalUrl(path)}</loc></url>`,
  );
  return `<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n${entries.join("\n")}\n</urlset>\n`;
}
