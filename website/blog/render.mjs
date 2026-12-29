import {
  escapeHtml,
  renderFooter,
  renderHeader,
  translator,
} from "../components.mjs";
import { canonicalUrl, siteOrigin } from "../sitemap.mjs";
import labels from "./messages.en.json" with { type: "json" };

export const blogIndex = "/blog/";
const text = translator(labels);
const dateFormat = new Intl.DateTimeFormat("en-US", {
  dateStyle: "long",
  timeZone: "UTC",
});
const isSlug = (value) =>
  typeof value === "string" && /^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(value);

function imagePath(id) {
  if (!isSlug(id)) throw new Error(`Invalid blog image: ${id}`);
  return `/media/blog/${id}.jpg`;
}

function avatar(author) {
  if (author.photo)
    return `<img class="avatar" src="${author.photo}" alt="" width="384" height="384">`;
  const initials = author.name
    .split(/\s+/)
    .map((part) => part[0])
    .join("");
  return `<span class="avatar" aria-hidden="true">${escapeHtml(initials)}</span>`;
}

function publication({ date, minutes }) {
  return `<span><time datetime="${date}">${dateFormat.format(new Date(date))}</time> · ${minutes} ${text("readTime")}</span>`;
}

function byline(post) {
  const { author } = post;
  return `<div class="byline">
    <a rel="author" href="${author.path}">${avatar(author)}<span>${escapeHtml(author.name)}</span></a>
    ${publication(post)}
  </div>`;
}

function cover(post, alt = "") {
  return `<img class="cover" src="${post.image}" alt="${escapeHtml(alt)}" width="1200" height="630">`;
}

function teaser(post, showAuthor) {
  return `<article class="teaser">
    ${cover(post)}
    <div>
      <h2><a href="${post.path}">${escapeHtml(post.title)}</a></h2>
      <p>${escapeHtml(post.description)}</p>
      ${showAuthor ? byline(post) : publication(post)}
    </div>
  </article>`;
}

function allPosts() {
  return `<a class="all-posts" href="${blogIndex}"><span aria-hidden="true">←</span> ${text("back")}</a>`;
}

function article(post, posts) {
  const others = posts.filter((entry) => entry !== post).slice(0, 2);
  return `<article>
    ${allPosts()}
    <header class="post-header">
      <div>
        <h1>${escapeHtml(post.title)}</h1>
        ${byline(post)}
      </div>
      ${cover(post, post.coverAlt)}
    </header>
    <div class="prose">${post.body}</div>
  </article>
  ${
    others.length
      ? `<aside class="more"><h2>${text("more")}</h2>
    ${others.map((entry) => `<a href="${entry.path}">${cover(entry)}${escapeHtml(entry.title)}</a>`).join("")}
  </aside>`
      : ""
  }`;
}

function profile(author, posts) {
  return `${allPosts()}
  <header class="profile">
    ${avatar(author)}
    <div><h1>${escapeHtml(author.name)}</h1><p>${escapeHtml(author.bio)}</p></div>
  </header>
  <div class="archive">${posts.map((post) => teaser(post, false)).join("")}</div>`;
}

function page(
  shared,
  { path, title, description, main, schema, image, imageAlt, author },
) {
  const url = canonicalUrl(path);
  const isProfile = schema["@type"] === "ProfilePage";
  const data = {
    "@context": "https://schema.org",
    url,
    description,
    ...schema,
  };
  return `<!doctype html>
<html lang="en" id="top">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <link rel="canonical" href="${url}">
  <title>${escapeHtml(title)}</title>
  <meta name="description" content="${escapeHtml(description)}">
  <meta property="og:type" content="${isProfile ? "profile" : author ? "article" : "website"}">
  <meta property="og:site_name" content="${escapeHtml(shared.brand)}">
  <meta property="og:title" content="${escapeHtml(title)}">
  <meta property="og:description" content="${escapeHtml(description)}">
  <meta property="og:url" content="${url}">
  <meta property="og:image" content="${canonicalUrl(image)}">
  <meta property="og:image:alt" content="${escapeHtml(imageAlt)}">
  <meta name="twitter:card" content="${isProfile ? "summary" : "summary_large_image"}">
  ${
    author
      ? `<meta name="author" content="${escapeHtml(author.name)}">
  <meta property="article:published_time" content="${schema.datePublished}">
  <meta property="article:author" content="${canonicalUrl(author.path)}">
  <link rel="author" href="${author.path}">`
      : ""
  }
  <script type="application/ld+json">${JSON.stringify(data).replaceAll("<", "\\u003c")}</script>
  <link rel="icon" href="/design/brand/assets/app-icon.svg" type="image/svg+xml">
  <link rel="stylesheet" href="/design/brand/tokens.css">
  <link rel="stylesheet" href="/components.css">
  <link rel="stylesheet" href="/blog/styles.css">
  <script src="/navigation.js" defer></script>
</head>
<body>
  <a class="skip" href="#main">${translator(shared)("skip")}</a>
  ${renderHeader(shared, { pathname: path })}
  <main id="main">${main}</main>
  ${renderFooter(shared, { pathname: path })}
</body>
</html>`;
}

function person({ name, path, photo }) {
  const url = canonicalUrl(path);
  return {
    "@type": "Person",
    "@id": `${url}#person`,
    name,
    url,
    image: photo && canonicalUrl(photo),
  };
}

function posting(post) {
  return {
    "@type": "BlogPosting",
    headline: post.title,
    url: canonicalUrl(post.path),
    datePublished: post.date,
    author: person(post.author),
    image: canonicalUrl(post.image),
  };
}

export async function renderBlog({ authors, posts }, shared, readPost) {
  const files = new Map();
  const paths = [];
  function add(options) {
    const file =
      options.path === blogIndex ? "blog/index.html" : options.path.slice(1);
    if (files.has(file)) throw new Error(`Duplicate blog path: ${file}`);
    files.set(file, page(shared, options));
    paths.push(options.path);
  }

  if (!posts.length) throw new Error("The blog has no posts.");
  const entries = await Promise.all(
    posts.map(async (post) => {
      const { slug: id, date, author, cover } = post;
      if (!isSlug(id) || !isSlug(author) || !Object.hasOwn(authors, author))
        throw new Error(`Invalid blog post or author: ${id}`);
      if (
        !/^\d{4}-\d{2}-\d{2}$/.test(date) ||
        !Number.isFinite(Date.parse(date)) ||
        new Date(date).toISOString().slice(0, 10) !== date
      )
        throw new Error(`Invalid publication date: ${date}`);
      const { photo } = authors[author];
      const body = await readPost(id);
      const words = body
        .replace(/<[^>]+>/g, " ")
        .trim()
        .split(/\s+/).length;
      return {
        ...post,
        path: `${blogIndex}${id}.html`,
        author: {
          ...authors[author],
          photo: photo && imagePath(photo),
          path: `${blogIndex}authors/${author}.html`,
        },
        image: imagePath(cover),
        minutes: Math.ceil(words / 225),
        body,
      };
    }),
  );
  entries.sort((a, b) => b.date.localeCompare(a.date));
  add({
    path: blogIndex,
    title: labels.title,
    description: labels.description,
    image: entries[0].image,
    imageAlt: entries[0].coverAlt,
    main: `<h1 class="masthead">${text("title")} <img src="/design/brand/assets/pencil-trail.svg" alt="" width="92" height="79"></h1>
    <div class="feed">${entries.map((post) => teaser(post, true)).join("")}</div>`,
    schema: {
      "@type": "Blog",
      name: labels.title,
      blogPost: entries.map(posting),
    },
  });
  for (const post of entries) {
    add({
      path: post.path,
      title: `${post.title} | ${labels.title}`,
      description: post.description,
      image: post.image,
      imageAlt: post.coverAlt,
      author: post.author,
      main: article(post, entries),
      schema: {
        ...posting(post),
        mainEntityOfPage: canonicalUrl(post.path),
        isPartOf: { "@type": "Blog", url: canonicalUrl(blogIndex) },
        publisher: {
          "@type": "Organization",
          name: shared.brand,
          url: siteOrigin,
        },
      },
    });
  }
  for (const group of Map.groupBy(
    entries,
    (post) => post.author.path,
  ).values()) {
    const { author, image, coverAlt } = group[0];
    add({
      path: author.path,
      title: `${labels.by} ${author.name} | ${labels.title}`,
      description: author.bio,
      image: author.photo || image,
      imageAlt: author.photo ? author.name : coverAlt,
      main: profile(author, group),
      schema: {
        "@type": "ProfilePage",
        mainEntity: { ...person(author), description: author.bio },
      },
    });
  }
  return { files, paths };
}
