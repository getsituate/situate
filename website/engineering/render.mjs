import {
  renderFooter,
  renderHeader,
  renderViewer,
  translator,
} from "../components.mjs";
import { canonicalUrl } from "../sitemap.mjs";

export const engineeringIndex = "/use-cases/software-engineers/";
const topics = {
  "daily-planning": {
    group: "day",
    next: ["working-rules", "scheduled-work"],
  },
  "pull-request-reviews": {
    group: "review",
    next: ["document-sources", "checking-sources"],
  },
  "drafting-replies": {
    group: "review",
    next: ["personal-notes", "connections"],
  },
  "meeting-preparation": {
    group: "day",
    next: ["spotting-blockers", "daily-planning"],
  },
  "spotting-blockers": {
    group: "day",
    next: ["meeting-preparation", "connections"],
  },
  connections: {
    group: "context",
    next: ["pull-request-reviews", "daily-planning"],
    guide: ["understand-connections-and-sources.html", "connections"],
  },
  "document-sources": {
    group: "context",
    next: ["personal-notes", "drafting-replies"],
    guide: [
      "understand-connections-and-sources.html#check-a-document-source",
      "connections",
    ],
  },
  "personal-notes": {
    group: "context",
    next: ["document-sources", "pull-request-reviews"],
    guide: ["use-a-note-in-chat.html", "notes"],
  },
  "checking-sources": {
    group: "review",
    next: ["document-sources", "personal-notes"],
  },
  "building-tools": {
    group: "tools",
    next: ["working-rules", "scheduled-work"],
  },
  "working-rules": {
    group: "tools",
    next: ["daily-planning", "meeting-preparation"],
    guide: ["adapt-a-plugin.html", "adapt"],
  },
  "scheduled-work": {
    group: "tools",
    next: ["daily-planning", "spotting-blockers"],
    guide: ["manage-scheduled-work.html", "schedule"],
  },
};

const work = [
  "daily-planning",
  "pull-request-reviews",
  "drafting-replies",
  "meeting-preparation",
  "spotting-blockers",
];
const chapters = {
  work,
  context: [
    "connections",
    "document-sources",
    "personal-notes",
    "checking-sources",
  ],
  tools: ["building-tools", "working-rules", "scheduled-work"],
};
const url = (slug) => `${engineeringIndex}${slug}.html`;
export const engineeringPaths = [
  engineeringIndex,
  ...Object.keys(topics).map(url),
];

function topicGroups(t, sections, field, slug) {
  return sections
    .map((section) => {
      const links = chapters[section].map(
        (id) =>
          `<a href="${url(id)}"${id === slug ? ' aria-current="page"' : ""}>${t(`${id}.${field}`)}</a>`,
      );
      return `<div><strong class="story-label">${t(`nav.${section}`)}</strong>
      ${links.join("")}</div>`;
    })
    .join("");
}

function trail(t, slug) {
  const groups = topicGroups(t, Object.keys(chapters), "label", slug);
  return `<nav class="eng-nav" aria-label="${t("nav.trail")}">
    <div class="eng-inner">
      <a class="eng-home" href="${engineeringIndex}"${slug ? ` title="${t("nav.homeHint")}"` : ' aria-current="page"'}>
        ${slug ? '<span aria-hidden="true" class="eng-back">←</span>' : ""}
        <span><span class="eng-profession">${t("nav.section")}</span><strong>${t("nav.home")}</strong></span>
      </a>
      <div class="eng-desktop">${groups}</div>
      <details class="eng-picker">
        <summary>${t("nav.all")}</summary>
        <div class="eng-list">${groups}</div>
      </details>
    </div>
  </nav>`;
}

function situations(t) {
  return work
    .map(
      (id) => `<li><a href="${url(id)}">
    <span class="eng-emblem eng-${id}" aria-hidden="true"></span>
    <span><strong>${t(`${id}.label`)}</strong><span>${t(`${id}.preview`)}</span></span>
    <span class="eng-arrow" aria-hidden="true">↗</span>
  </a></li>`,
    )
    .join("");
}

function makeYourOwn(t, slug) {
  const guide = slug === "building-tools";
  const target = guide
    ? "/guides/build-your-first-plugin.html"
    : url("building-tools");
  return `<a class="eng-personal" href="${target}">
    <img src="/media/illustrations/engineering-radar.svg" alt="" width="160" height="66" />
    <span>${t(guide ? "guide.plugin" : "nav.build")} <span aria-hidden="true">→</span></span>
  </a>`;
}

function related(t, { next, guide }) {
  const links = next.map(
    (id) =>
      `<a href="${url(id)}">${t(`${id}.question`)} <span aria-hidden="true">→</span></a>`,
  );
  return `<nav class="eng-next" aria-labelledby="next-title">
    <h2 class="story-label" id="next-title">${t("nav.next")}</h2>
    <div>${links.join("")}</div>
    ${guide ? `<p>${t("nav.guide")} · <a href="/guides/${guide[0]}">${t(`guide.${guide[1]}`)}</a></p>` : ""}
  </nav>`;
}

function screen(t, name, first = false) {
  const title = t(`screen.${name}.title`);
  const file = name === "search" ? "handbook" : name;
  const src = `/media/engineering-radar/${file}.webp`;
  const [width, height] = {
    setup: [1280, 800],
    today: [738, 870],
    brief: [738, 870],
    confirmed: [738, 870],
    posted: [885, 804],
  }[name] ?? [1190, 886];
  return `<a class="eng-screen screen-${name}" href="${src}" data-viewer data-title="${title}">
    <span class="eng-frame" style="--width:${width};--height:${height}">
      <img src="${src}" width="${width * 2}" height="${height * 2}" ${first ? 'fetchpriority="high"' : 'loading="lazy"'} alt="${t(`screen.${name}.alt`)}" />
    </span>
    <span class="eng-caption"><span>${title}</span><span>${t("screen.expand")} <span aria-hidden="true">↗</span></span></span>
  </a>`;
}

function page(shared, catalog, template, slug, copy = catalog) {
  const body = translator(copy);
  const t = translator(catalog);
  const site = translator(shared);
  const topic = topics[slug];
  const pathname = slug ? url(slug) : engineeringIndex;
  const title = slug
    ? `${t(`${slug}.label`)} · ${t("overview.title")}`
    : t("overview.title");
  let first = true;
  const story = template.replace(/\{\{([\w.-]+)\}\}/g, (_, key) => {
    if (key === "overview.situations") return situations(t);
    if (key === "overview.explore")
      return topicGroups(t, ["context", "tools"], "question");
    if (key === "topic") return t(`${slug}.label`);
    if (key === "workspace.start" && slug) return t(`${slug}.start`);
    if (key === "try")
      return `<a class="eng-try" href="#workspace">${t("workspace.try")} <span aria-hidden="true">↓</span></a>`;
    if (key.startsWith("screen.")) {
      const link = screen(t, key.slice(7), first);
      first = false;
      return link;
    }
    return key.startsWith("workspace.") ? t(key) : body(key);
  });
  return `<!doctype html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <link rel="canonical" href="${canonicalUrl(pathname)}" />
    <meta name="description" content="${body(`${slug ?? "overview"}.description`)}" />
    <title>${title}</title>
    <link rel="icon" href="/design/brand/assets/app-icon.svg" type="image/svg+xml" />
    <link rel="stylesheet" href="/design/brand/tokens.css" />
    <link rel="stylesheet" href="/components.css" />
    <link rel="stylesheet" href="${engineeringIndex}styles.css" />
    ${topic ? `<link rel="stylesheet" href="${engineeringIndex}${topic.group}.css" />` : ""}
    <script src="/navigation.js" defer></script>
    <script src="/script.js" defer></script>
  </head>
  <body id="top">
    <a class="skip" href="#main">${site("skip")}</a>
    ${renderHeader(shared, { pathname })}
    <div class="eng-layout">
      ${trail(t, slug)}
      <main id="main" tabindex="-1">
      ${
        topic
          ? `<article class="story story-${topic.group}" id="story">${story}</article>
      ${makeYourOwn(t, slug)}
      ${related(t, topic)}`
          : story
      }
      </main>
    </div>
    ${renderFooter(shared, { pathname })}
    ${renderViewer(shared)}
  </body>
</html>`;
}

export async function renderEngineering(shared, read) {
  const files = new Map();
  const write = (route, content) => files.set(route.slice(1), content);
  const catalog = {
    ...JSON.parse(await read("messages.en.json")),
    ...JSON.parse(await read("flow.en.json")),
  };
  const setup = await read("workspace.html");
  const overview = (await read("index.html"))
    .replace("{{flow}}", await read("flow.html"))
    .replace("{{workspace}}", setup);
  write(
    engineeringIndex + "styles.css",
    [
      await read("styles.css"),
      await read("flow.css"),
      await read("topics.css"),
    ].join("\n"),
  );
  write(engineeringIndex + "index.html", page(shared, catalog, overview));
  const groups = new Set(Object.values(topics).map(({ group }) => group));
  for (const group of groups) {
    write(`${engineeringIndex}${group}.css`, await read(`${group}/story.css`));
    const messages = JSON.parse(await read(`${group}/messages.en.json`));
    for (const [slug, topic] of Object.entries(topics)) {
      if (topic.group === group)
        write(
          url(slug),
          page(
            shared,
            catalog,
            (await read(`${group}/${slug}.html`)) + setup,
            slug,
            messages,
          ),
        );
    }
  }
  return { files, paths: engineeringPaths };
}
