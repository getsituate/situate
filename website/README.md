# Situate website

The landing page introduces Situate’s customizable tools, AI providers, local files and optional sync pilot. Visitors can try a meeting view that combines a calendar with personal notes, explore a custom dashboard and morning briefing, and see how a draft reply draws on connected sources. The website does not run plugins or send requests to an AI provider.

## Preview

From the repository root, with Node.js 24 or newer:

```sh
node tools/prepare-client.mjs
node website/site.mjs
```

Open `http://127.0.0.1:4173/` for the landing page, `/principles.html` for Principles, `/guides/` for the user guide or `/blog/` for the blog. Legal pages are available at `/legal-notice.html` and `/privacy.html`, linked from every page's footer. Both preview servers redirect `/product.html` and `/system/` to `/`.

Set `PORT` to use a different local port. The server binds only to `127.0.0.1` and serves the website and approved brand asset paths, not arbitrary repository files. No app account or AI execution is connected. Optional consented PostHog analytics runs only on the exact production origin when configured; loopback and public previews do not send analytics. The optional platform waitlist loads EmailOctopus and Google services only after the visitor chooses **Open sign-up form**; it can submit real subscription requests.

For a freshly built preview, use **Build & open website** (`w`) in `./dev.sh`. The console offers to install missing build dependencies, then builds `website/dist`, including the AsciiDoc guide, and opens the browser on a free loopback port. Stop the preview from the console; rerun it to rebuild after changes. Nothing is deployed.

After preparing dependencies, the server-only equivalent is:

```sh
node website/site.mjs --build --serve
```

This prints the local URL and keeps serving until stopped. It chooses an available port independently of `PORT`; it does not open a browser on its own. Root-relative asset and navigation URLs require HTTP serving rather than opening `website/dist/index.html` as a local file.

## Publish a blog post

Create `website/blog/posts/<slug>.en.md`. The filename sets the public URL:
`finding-old-notes.en.md` becomes `/blog/finding-old-notes.html`. Use lowercase
letters, digits and hyphens. Keep the filename when editing a published post.
Reserve this directory for posts. The build rejects other filenames and
articles that render without text.

```markdown
---
title: Finding Old Notes
author: marcus-held
date: 2027-01-02
description: How to find a decision when you remember the meeting but not the filename.
cover: meeting-notes.jpg
coverAlt: A notebook open to a meeting agenda.
---

Start with what you remember about the meeting.

## Search by date

Try the week before the deadline.
```

The title becomes the page heading. Use Markdown for the body, or inline HTML
when you need a specific anchor. The build preserves HTML, so review it as
website code. Use an author ID from `website/blog/authors.en.json`. Add a profile
there only for a new author.

Every post needs a cover image. Put a 1200 × 630 image in `website/media/blog/`
and use its filename for `cover`. Use lowercase letters, digits and hyphens
with a `.jpg`, `.png` or `.webp` extension. Describe the image in `coverAlt`.
The build fails if either field is missing or blank, or the file is missing.

[Preview the website](#preview) and open `/blog/`. Every build includes all
posts, newest first. The date sets the order, not a publication schedule.
The build updates the author archive, related links, social metadata and
sitemap. Merge the post and any new images into `main` for the regular
[website deployment](#deployment).

## Content and assets

`index.html`, `styles.css` and `script.js` define the landing page. `principles.html` and `principles.css` use the same `messages.en.json` catalog. Templates use `{{key}}` placeholders, escaped when served or built. Keep visible text and accessible labels in the catalog; dynamic controls read translated labels from data attributes.

`components.mjs` owns the shared header/menu, footer and image viewer, including their link lists and accessible labels. `components.css` owns their desktop, mobile and print styles; shared labels remain in `messages.en.json`. The landing page uses `{{site.header}}`, `{{site.footer}}` and `{{site.viewer}}`. Principles, the guides, the blog and legal pages share the header and footer. The `menuLinks` list contains page destinations; each entry uses a catalog key for its label. Both desktop and mobile navigation render that list and mark the current page. Section links stay within page content, while Download leads to the landing page’s download section. Reading progress appears on the landing page. On small screens, the full-width header keeps Download visible; the labeled Menu disclosure opens a full-width, scrollable list. The menu works without JavaScript; `navigation.js` adds dismissal on link selection, outside clicks, Escape and keyboard focus leaving the header.

`legal/pages.json` defines legal-page structure and anchors, while `legal/messages.en.json` supplies their wording. `legal/render.mjs` and `legal/styles.css` provide the reading layout without loading landing-page scripts. The ordinary preview and static build use the same rendering path. The catalogs, renderer and editorial review are not served or copied into static output. Review [legal publication blockers](legal/review.md) before deployment; including the pages in a build does not approve their content.

The page references the canonical [Situate brand](../design/brand/README.md) tokens, wordmark, Bend SVGs and original illustrations. It uses installed system fonts. The optional analytics SDK is served locally. See [asset provenance and rights](../design/brand/docs/provenance.md). The website does not grant additional license or redistribution rights.

Downloads use platform names without logos. Platform artwork in `media/platforms/` retains its [source and rights records](media/platforms/provenance.json) and [legal attribution](/legal-notice.html#icon-credits).

The landing page opens with a scripted preview of how a calendar question becomes a **Today** view. `hero.mjs` shares the calendar demo’s meetings and icons. `hero.js` plays the sequence once while the window is in view. Visitors can pause it or skip to the agenda. Reduced motion shows the agenda immediately. Without JavaScript, the landing page shows the native project check-in instead.

At `#try`, `meeting-demo.mjs` renders a scripted calendar demo using the app’s icons and sample text from `messages.en.json`. The chat shows how Situate builds and adapts **Today**. Visitors open the view from the sidebar and can find the same Markdown notes under **Files** or through a meeting. `meeting-demo.js` keeps navigation, file search and agenda changes in memory. It shows a hint after a pause and skips the simulated wait when visitors prefer reduced motion. Neither calendar choice signs in or contacts a service. Without JavaScript, visitors can still read the two guests’ notes. The weekly review guide offers two Markdown downloads from `examples/`. `guides/render.mjs` adds the exercise to the web edition at `/guides/build-a-weekly-review.html#sample-notes`.

The two plugin examples at `#plugins` use fictional data. `hiking-dashboard.mjs` generates the charts and goal percentages from weekly totals. The [Dolomites cover](media/illustrations/dolomites.webp) is a text-to-image illustration generated with OpenAI GPT Image 2.5 Sunburst and resized for the dashboard. It is not an app screenshot. **Run now** plays the morning briefing from `messages.en.json`. Without JavaScript, the schedule and message appear together. The chart selector works in either mode.

At `#story`, scrolling moves from the accountant’s email to the Situate conversation and the unsent draft. `travel-story.js` uses the page’s blockquote for the request and `story.reply.*` for the prepared answer. The notification and chat are HTML. **Email**, **Chat** and **Draft** open the original screenshots. Without JavaScript, with reduced motion or on short screens, the screenshots appear alongside the text instead.

### App screenshots

The landing page uses `media/projects*.webp` without JavaScript and `media/accountant-*.webp` in the accountant example. The project example uses a separate capture of the same macOS conversation in a narrower window. Principles reuses a screenshot from the [user guide](../client/app/src/user-guide/content/assets/) at `/guides/assets/`. See [the capture manifest](media/manifest.json) for the project, accountant and birthday examples and the GitHub README image. It records the app builds, image dimensions and checksums. The static site includes the [provider icons’ MIT notice](media/provider-icons-license.txt).

For the project review, save `examples/website.txt` and `examples/workshop.txt` as `Website.md` and `Workshop.md` in a fresh Studio workspace. Capture the initial question with both files unchanged. For the [birthday example](media/birthday-fixture.json), use a separate workspace. The conversation illustrates a saved draft and a calendar entry. Use the supplied reply rather than connecting real accounts or sending invitations.

For the accountant story, capture the single request and its prepared reply in a separate Studio workspace. Use an offline Thunderbird profile for the incoming email and the reply in Drafts. In `Trips.xlsx`, match the Leipzig sheet to the dates and starting points in `index.html`. The one-way road estimates use the route summaries from ADAC Maps for [Berlin to Leipzig](https://maps.adac.de/routenplaner/route-von-berlin-nach-leipzig) (192 km in March and October) and [Dresden to Leipzig](https://maps.adac.de/routenplaner/route-von-dresden-nach-leipzig) (122 km in September). The three trips total five days and an estimated 506 km, excluding return journeys. Attach the workbook, the March parking receipt and the September hotel bill. The October invoice is still missing.

Capture the English macOS app in the [test VM](../docs/development/testing.md#native-tests-in-a-macos-vm) with the [native window capture tool](../client/README.md#visual-review-and-screenshots). For `mobile.webp`, open the same note in the iOS app on the [registered simulator](../docs/development/testing.md#native-ios-application-journey). Review each PNG for private data, clipped text and overlays before converting it to lossless WebP with `cwebp -z 9 input.png -o output.webp`.

Update the manifest with the build, byte count and SHA-256 of each replacement. If the window or device size changes, check the image dimensions in the templates and the viewer’s **Actual size** setting. Refresh and verify the [website baselines](#checks-and-static-output).

## Downloads

The primary download action leads to `#download`. **See it in action** jumps to the calendar demo at `#try`. **Set your own rules** leads to the plugin examples at `#plugins`. The other links below the introduction lead to the sections on local files, AI and source code on `/principles.html`.

`download.js` highlights the visitor’s platform using browser-provided system information, including iPadOS desktop browsing. Other platforms remain in a compact list with their download or waitlist action. Unknown systems and visitors without JavaScript see a neutral list of all five platforms. Detection does not fetch additional information, store a preference, start a download or select a waitlist subscription.

The macOS download control starts disabled. `download.js` requests `/releases/current/download.json` without caching, credentials or a referrer and enables the link only after validating the direct-release descriptor. Missing, paused or invalid metadata leaves it unavailable; restoring a page from browser history revalidates it. Without JavaScript, the availability message remains readable and the control stays disabled. Linux, iOS and Android link to one waitlist; each link adds that platform to the selection without loading third-party services.

Windows downloads use `/releases/windows/current/download.json`. Both entries in `installers` (`x64` and `arm64`) must include a size, SHA-256 digest and exact versioned installer URL under the release origin, using the same origin policy as macOS. Without a valid descriptor neither button is enabled. The site uses browser architecture hints locally to emphasize a matching 64-bit Windows installer; missing or ambiguous hints leave both choices equally prominent. No installer is requested until the visitor confirms the unsigned-installer notice. The Windows app's update feed is independent of the website download descriptor.

The descriptor supplies `version` (SemVer), `url`, `sha256` (64 hexadecimal characters), `size` (positive safe-integer bytes), `minimumSystemVersion`, `architecture` (`universal`, `aarch64` or `x86_64`) and `distribution: "direct"`. Additional fields are ignored. The URL must be an exact HTTPS `<release-origin>/releases/<version>/<artifact>.dmg` URL, without credentials, port, query, fragment or nested paths. The release origin is `https://getsituate.com`, except on `https://reboot.getsituate.com`, which accepts only its own preview-origin artifacts. The page displays the declared version, minimum macOS version and architecture without guessing the visitor’s hardware.

Descriptor validation is not browser verification of the DMG bytes or Apple signatures; the publisher must verify artifacts before activating the coherent website/updater metadata. The download validator retains preview-origin isolation for test fixtures; public preview hosting is retired, and `reboot.getsituate.com` redirects to production. Mutable metadata must use no-store/revalidation; versioned artifact bytes are immutable. Pausing delivery should return an unavailable HTTP response rather than an older release. Artifact requests bypass the legacy download counter and carry no download IDs or analytics. Consented website analytics measures link clicks separately, not transfer completion or installation.

Before publication, verify the advertised capabilities, platforms, service availability, pricing, source release and licensing. The copy does not establish present availability or grant a project license.

## Platform waitlist

`platform-waitlist.js` loads the shared EmailOctopus form after the visitor requests it. The form currently uses field 3 for Windows, Linux, iOS and Android (multiple choice, values 1–4), and field 4 for optional beta interest (single choice, yes=1/no=2). At least one platform must be chosen before submission. No beta choice is selected by the website.

The adapter waits for both choice components and reCAPTCHA, validates the field mapping, and applies pending selections through the provider's controls. The site hides Windows without changing the provider's choice values or existing subscriptions. Renaming, reordering or changing these fields requires reviewing the adapter and tests. Form-load failures offer a contact fallback; uncertain submission outcomes do not trigger automatic retries. New subscriptions require confirmation in EmailOctopus; browser success is not proof of email delivery or confirmation. Verify the list's double-opt-in, existing-contact update and suppression behavior before publication. This form is also used by the legacy website, so provider-side changes affect both.

Provider scripts, fonts and branding are remote, not redistributed in the build. Preview, built-preview and Nginx policies permit their specific origins without allowing inline scripts or native form navigation. Keep these policies aligned when the embed's dependencies change. The browser suite intercepts provider requests with synthetic fixtures and never adds subscribers; live delivery and unsubscribe checks require a separately approved test address.

## Website analytics

The static build consumes only `SITUATE_POSTHOG_TOKEN` for analytics. Set it to the **Situate project's public project token**, not a personal API key or the prototype token. Explicit environment values take precedence, including an empty value that disables analytics. Outside CI, an unset variable falls back to the private repository-root `.env`, parsed as data and required to be a regular owner-only file (`0600`). CI uses environment values only. Missing configuration disables analytics; malformed nonempty tokens fail the build without printing their contents. The PostHog CLI credentials in `.env` are not website build inputs and never enter browser configuration.

[Reload the production Nginx rules](../infrastructure/production/blue-green/state/README.md#reload-the-origin) before publishing a website that depends on them. Website activation replaces only static files. The browser posts events to `/bend/e/`. Nginx forwards them to PostHog EU over HTTPS without client IP headers, cookies or the browser's query string. A missing proxy stops event delivery; the browser does not fall back to a direct connection.

The build emits `analytics-config.js` containing only that public token. The SDK loads only after explicit consent on `https://getsituate.com`; source preview always emits empty configuration. Preview deployments, loopback servers and other origins never send production analytics. The footer’s **Analytics preferences** control remains available after accepting or declining, including on local previews and when analytics is not configured. Open it locally to test the controls without loading PostHog. Rebuild to change or remove configuration. Do not activate it until the project, retention, processor agreement and applicable transfer safeguards are verified and the privacy notice states them.

`analytics.js` collects only `$pageview`, `$pageleave`, `$web_vitals`, `download_clicked`, `waitlist_form_opened` and `waitlist_signup_reported`. The latter is a provider-reported form result, not confirmed subscription. Analytics consent is independent of form loading and subscription consent. Preferences expire after 180 days. Visitors who allowed analytics before page exits and performance were added are asked again; existing declines are honored. The footer control permits withdrawal and clears analytics identifiers where storage is accessible. Re-enabling after an initialized SDK was stopped reloads the page. Already dispatched requests cannot be recalled.

Autocapture, replay, heatmaps, exceptions, console logs and flags are disabled. Page exits include the matching page view ID and elapsed time; performance events include only numeric metric values, not attribution details. The outgoing allowlist omits raw URLs, query strings, fragments, campaign parameters, email addresses and form contents. The SDK stays in memory to avoid persisting raw attribution URLs. The website stores the pseudonymous browser ID and keeps the visit ID and last event time in tab storage to link navigation within the same tab. A new visit starts after 30 minutes of inactivity. Duration and bounce metrics cover only consented traffic and may miss exits when a browser interrupts delivery.

The unmodified SDK, performance extension and their notices are vendored in `vendor/`; [provenance](vendor/README.md) records the pinned package and hashes. Builds require no analytics package installation or remote asset download.

## Deployment

The `/product.html` redirect requires the Nginx configuration in `infrastructure/production/docker/nginx.conf`. Wait for [Deploy backend](../infrastructure/production/blue-green/README.md#workflow-inputs) to reload the origin before switching the static files. Nginx serves the original page while it exists and redirects to `/` once it is absent.

See [production deployment](../infrastructure/production/README.md#production-services-and-traffic-activation) for website publication and SSH configuration. The [former public preview](../infrastructure/website/README.md) is retired and redirects to production.

## Checks and static output

```sh
node --test website/site.test.mjs website/download.test.mjs
node website/browser.test.mjs
node website/site.mjs --build
```

The browser check includes navigation between the landing page, Principles, guides, blog posts, author profiles and legal pages, the calendar demo, its source notes and agenda options, the sample downloads, the accountant example and the image viewer, narrow-screen reflow, keyboard access, reduced motion and no-JavaScript rendering. Legal-page checks also cover print output. Run `node website/legal/browser.test.mjs` for those checks alone. The browser check requires the client’s installed Playwright package and Google Chrome. `WEBSITE_PLAYWRIGHT_MODULE` can point to another existing Playwright installation; `WEBSITE_BROWSER_CHANNEL` selects an installed browser channel. It does not download browsers. Screenshots go to a temporary directory, or to `WEBSITE_SCREENSHOTS` when set. These are review images, not product visual-regression references or native-device qualification.

The repository test runner includes website contracts in `design-website-unit`. The
`design-website-browser` check runs on affected pull requests and merge groups.
It opens every generated HTML page in Chromium on desktop and mobile, checks
internal links, anchors and images, then runs the functional browser suite.
For the blog, it checks each page for horizontal overflow and attaches a
full-page screenshot to the report. Visual comparisons use fixed examples of
the blog index, article and author profile, so publishing a post needs no
baseline update. Other pages use full-page comparisons of the build itself.

```sh
python3 tools/pipeline-container.py website check
# After an intentional visual change:
python3 tools/pipeline-container.py website update
python3 tools/pipeline-container.py website check
```

Both commands use the same pinned Linux/amd64 tool image. Review updated
images under `website/visual/baselines/` and remove references for deleted
pages. CI never writes references. Open
`test-results/website-visual/html/index.html` for the comparison report; failed
CI runs attach it as `website-visual-report`.

The build writes the localized landing page and its assets to the ignored `website/dist/` directory. Its `index.html` is the site entry point; `principles.html`, `legal-notice.html` and `privacy.html` are standalone pages with the same navigation. When you reuse an output folder, the build removes the former comparison stylesheet, variant directories and retired files from the product tour and accountant story. Serve that directory at an origin root because asset URLs are root-relative. The build generates `sitemap.xml` with the canonical URLs of all public pages, including the guides, blog posts and author profiles. The local preview servers send `X-Robots-Tag: noindex, nofollow`.
