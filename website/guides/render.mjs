import { readFileSync } from "node:fs";
import {
  escapeHtml,
  renderFooter,
  renderHeader,
  translator,
} from "../components.mjs";
import { canonicalUrl, sitemap } from "../sitemap.mjs";
import guideMessages from "./messages.en.json" with { type: "json" };

export const guideIndex = "/guides/";
const indexPath = guideIndex;
const currentPath = (id) => `${indexPath}${encodeURIComponent(id)}.html`;
const text = translator(guideMessages);

function renderPage(siteMessages, title, main, pathname, summary) {
  return `<!doctype html>
<html lang="en" id="top">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <link rel="canonical" href="${canonicalUrl(pathname)}">
  <title>${escapeHtml(title)} | Situate</title>
  <meta name="description" content="${escapeHtml(summary)}">
  <link rel="icon" href="/design/brand/assets/app-icon.svg" type="image/svg+xml">
  <link rel="stylesheet" href="/design/brand/tokens.css">
  <link rel="stylesheet" href="/styles.css">
  <link rel="stylesheet" href="/components.css">
  <link rel="stylesheet" href="/guides/reading.css">
  <link rel="stylesheet" href="/guides/styles.css">
  <link rel="stylesheet" href="/guides/callouts.css">
  <script src="/navigation.js" defer></script>
  <script src="/guides/topics.js" defer></script>
</head>
<body>
  <a class="skip" href="#main">${text("skip")}</a>
  ${renderHeader(siteMessages, { pathname })}
  ${main}
  ${renderFooter(siteMessages, { pathname })}
</body>
</html>`;
}

function renderFeatured({ featured, byId }) {
  const [lead, ...others] = featured.map((id) => byId.get(id));
  if (!lead) return "";
  return `<section class="guide-index-group">
    <h2>${text("startHere")}</h2>
    <a class="guide-featured-lead" href="${currentPath(lead.id)}" aria-labelledby="guide-feature-title" aria-describedby="guide-feature-summary">
      <div>
        <h3 id="guide-feature-title">${escapeHtml(lead.title)} <span aria-hidden="true">→</span></h3>
        <p id="guide-feature-summary">${escapeHtml(lead.summary)}</p>
      </div>
      <div class="guide-featured-art">
        <img src="/design/brand/assets/open-book.svg" width="280" height="210" alt="">
      </div>
    </a>
    ${
      others.length
        ? `<ul class="guide-list guide-index-links">
      ${others
        .map(
          ({ id, title, summary }) => `<li>
        <h3><a href="${currentPath(id)}">${escapeHtml(title)}</a></h3>
        <p>${escapeHtml(summary)}</p>
      </li>`,
        )
        .join("\n")}
    </ul>`
        : ""
    }
  </section>`;
}

function renderIndex(manual) {
  return `<main id="main" class="guide-shell" tabindex="-1">
    <div class="guide-layout">
      ${renderTopics(manual)}
      <div class="guide-home">
        <h1>${text("guides")}</h1>
        ${renderFeatured(manual)}
      </div>
    </div>
  </main>`;
}

function renderTopics({ chapters, byId }, activeId) {
  return `<nav class="guide-navigation" aria-label="${text("topics")}">
    <div class="guide-navigation-header">
      <a class="guide-navigation-home" href="${indexPath}"${activeId ? "" : ' aria-current="page"'}>${text("guides")}</a>
      <button type="button" class="guide-topics-toggle" aria-controls="guide-topics" aria-expanded="false" hidden>${text("allTopics")}</button>
    </div>
    <div class="guide-topics" id="guide-topics">
      ${chapters
        .map(({ title, groups }, chapterIndex) => {
          const chapterOpen = activeId
            ? groups.some(({ articles }) => articles.includes(activeId))
            : chapterIndex === 0;
          return `<details class="guide-chapter"${chapterOpen ? " open" : ""}>
          <summary>${escapeHtml(title)}</summary>
          ${groups
            .map(({ title, articles }, groupIndex) => {
              const groupOpen = activeId
                ? articles.includes(activeId)
                : chapterOpen && groupIndex === 0;
              return `<details class="guide-topic-group"${groupOpen ? " open" : ""}>
              <summary>${escapeHtml(title)}</summary>
              <ul class="guide-list">
                ${articles.map((id) => `<li><a href="${currentPath(id)}"${id === activeId ? ' aria-current="page"' : ""}>${escapeHtml(byId.get(id).title)}</a></li>`).join("\n")}
              </ul>
            </details>`;
            })
            .join("\n")}
        </details>`;
        })
        .join("\n")}
    </div>
  </nav>`;
}

function renderSections(sections) {
  if (!sections.length) return "";
  return `<nav class="guide-sections" aria-labelledby="guide-sections-label">
      <h2 id="guide-sections-label" class="guide-nav-title">${text("onThisPage")}</h2>
      <ul class="guide-list">
        ${sections
          .map(
            ({ id, title }) =>
              `<li><a href="#${encodeURIComponent(id)}">${escapeHtml(title)}</a></li>`,
          )
          .join("\n        ")}
      </ul>
    </nav>`;
}

function reviewSamples() {
  return `<section class="sect1">
    <h2 id="sample-notes">${text("review.title")}</h2>
    <p>${text("review.intro")}</p>
    <ul>
      <li><a href="/examples/website.txt" download="Website.md">${text("review.website")}</a></li>
      <li><a href="/examples/workshop.txt" download="Workshop.md">${text("review.workshop")}</a></li>
    </ul>
    <p>${text("review.chat")}</p>
    <div class="guide-input"><pre>${text("review.request")}</pre></div>
    <p>${text("review.check")}</p>
  </section>`;
}

function renderArticle(article, manual) {
  const { id, title, summary, sections, html } = article;
  const samples = id === "build-a-weekly-review";
  const contents = samples
    ? [
        ...sections,
        { id: "sample-notes", title: guideMessages["review.title"] },
      ]
    : sections;
  // The fragment comes from reviewed local AsciiDoc, not from requests.
  return `<main id="main" class="guide-shell" tabindex="-1">
    <div class="guide-layout">
      ${renderTopics(manual, id)}
      <article class="guide-article" aria-labelledby="guide-title">
        <header class="guide-heading">
          <h1 id="guide-title">${escapeHtml(title)}</h1>
          <p>${escapeHtml(summary)}</p>
        </header>
        ${renderSections(contents)}
        <div class="guide-prose">${html}${samples ? reviewSamples() : ""}</div>
      </article>
    </div>
  </main>`;
}

export function renderGuides(manual, siteMessages) {
  const { articles } = manual;
  const navigation = {
    ...manual,
    byId: new Map(articles.map((article) => [article.id, article])),
  };
  const files = new Map([
    [
      "guides/index.html",
      renderPage(
        siteMessages,
        guideMessages.indexTitle,
        renderIndex(navigation),
        indexPath,
        guideMessages.indexDescription,
      ),
    ],
    ...articles.map((article) => {
      const path = currentPath(article.id);
      const title = guideMessages[`${article.id}.pageTitle`] ?? article.title;
      const summary = guideMessages[`${article.id}.summary`] ?? article.summary;
      return [
        path.slice(1),
        renderPage(
          siteMessages,
          title,
          renderArticle({ ...article, summary }, navigation),
          path,
          summary,
        ),
      ];
    }),
    ["guides/styles.css", readFileSync(new URL("styles.css", import.meta.url))],
    [
      "guides/callouts.css",
      readFileSync(
        new URL("../../design/brand/guide-callouts.css", import.meta.url),
      ),
    ],
    [
      "guides/reading.css",
      readFileSync(
        new URL("../../design/brand/guide-reading.css", import.meta.url),
      ),
    ],
    ["guides/topics.js", readFileSync(new URL("topics.js", import.meta.url))],
    ...[...manual.assets].map(([path, bytes]) => [`guides/${path}`, bytes]),
  ]);
  const paths = [indexPath, ...articles.map(({ id }) => currentPath(id))];
  files.set("guides/sitemap.xml", sitemap(paths));
  return { files, paths };
}
