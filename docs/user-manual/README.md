# Situate user guide

The website and desktop app build the guide from [the same AsciiDoc sources](../../client/app/src/user-guide/content/). The website serves static article pages. The app keeps a local copy under **Settings → User guide**.

## Preview the guide

Use **Build & open website** (`w`) in `./dev.sh` and choose **Guides**. For a browser-only preview from the repository root:

```sh
node tools/prepare-client.mjs
node website/site.mjs --build --serve
```

Open `/guides/` on the printed URL. Restart the server after editing an article. The desktop app includes the same articles on its next build or development server start.

To preview the guide in the design workshop, rebuild the local bundle and start the [workshop](../development/design-workshop.md):

```sh
node docs/user-manual/render.mjs --workshop
npm --prefix client run dev --workspace @situate/workshop
```

In the workshop controls, choose **Settings → User guide → Guide contents**, then **Open preview**.

## Add or update an article

In `client/app/src/user-guide/content/`, place English articles in `articles/` and list their IDs in `catalog.json` in reading order. The `featured` list controls the recommendations separately. Give each article a title and a `:description:`. Give each section an explicit ID, such as `[[choose-a-folder]]`, and keep existing IDs when editing headings. Use AsciiDoc `xref:` links inside the guide. Referenced PNG, WebP and JPEG files belong in `assets/`. German articles in `de/` use the same filenames and section IDs.

For an external reference, use a verified HTTPS URL from [the guide’s approved links](../../client/app/src/user-guide/content/external-links.json).

Use `TIP:` for an optional recommendation or shortcut and `NOTE:` for context that helps readers interpret a step or result. Put the block next to the relevant instruction. Keep required actions and consequential warnings in the main flow.

For text readers can enter, use a titled literal block with the `.guide-input` role. It preserves the exact text. Use a quote block only for quoted material and a source block such as `[source,markdown]` when the syntax itself matters.

```adoc
[.guide-input]
.Example message
....
Find the note where I listed the balcony measurements.
....
```

Tables can have a title before their opening `|===` delimiter. Use `#text#` for a meaningful inline highlight, not routine emphasis. Guide articles must pass the HTML and link checks; raw HTML does not bypass them.

Run `node --test client/scripts/user-guide.test.mjs website/guides/check.mjs` to check the catalog, rendered pages and links. Set `GUIDE_BROWSER=1` to include the Chromium navigation check.
