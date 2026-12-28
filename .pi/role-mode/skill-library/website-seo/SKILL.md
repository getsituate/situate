---
name: website-seo
description: Improve or audit Situate’s organic Google and Bing results, from search intent to crawling and indexing (SEO).
---

# Trace a search to a useful page

Match a query to the page that best answers it. A comparison of note-taking methods calls for examples; a question about setting up Situate belongs in `/guides/`. Treat unmeasured demand as a hypothesis. Don’t create a page for each wording variant.

Can visitors follow a descriptive `<a href>` in the built HTML and find the promised answer without JavaScript? Use the [searcher’s words](https://developers.google.com/search/docs/essentials) naturally in the title and main heading. Check that the description doesn’t promise a built-in feature when the page shows a custom tool.

## Check the public URL

- Test [preview and a fresh build](../../../../website/README.md#preview). [site.mjs](../../../../website/site.mjs) routes preview requests separately from `renderBuild`.
- Match internal links, the absolute canonical and `sitemap.xml` to the final `200` URL on `https://getsituate.com`. Use `/` and `/guides/` instead of `index.html`. The [root sitemap checks](../../../../website/guides/check.mjs) expect guide URLs in both sitemaps. For a [permanent move](https://www.bing.com/webmasters/help/webmaster-guidelines-30fba23a), verify a direct redirect from the old URL. [Sitemap entries](https://developers.google.com/search/docs/crawling-indexing/consolidate-duplicate-urls) carry less weight than redirects or canonical links.
- Both local servers deliberately send `X-Robots-Tag: noindex, nofollow`. [Production Nginx](../../../../infrastructure/production/docker/nginx.conf) serves `/robots.txt`. Compare [expected delivery](../../../../infrastructure/production/immutable/website_content.py) with live headers, HTML robots tags and crawl access. Blocking a crawler can [hide a `noindex` directive](https://developers.google.com/search/docs/crawling-indexing/block-indexing).

## Measure the result

Distinguish a local check, a live response and confirmed indexing. If a page is missing, check the engine’s URL inspection result and selected canonical before rewriting it.

With authorized data, compare impressions, clicks and click-through rate for the same query and page over comparable periods in [Google Search Console](https://support.google.com/webmasters/answer/7576553?hl=en) and [Bing Webmaster Tools](https://www.bing.com/webmasters/help/search-performance-c680da36) separately. In Bing, use the keyword’s page breakdown rather than combined Web and Chat totals. [Download clicks](../../../../website/README.md#website-analytics) don’t establish installs or identify the search query.
