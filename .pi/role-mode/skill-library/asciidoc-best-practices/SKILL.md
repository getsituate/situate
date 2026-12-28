---
name: asciidoc-best-practices
description: Write or debug Situate architecture .adoc files, chapter includes, anchors, and links in the assembled Asciidoctor output.
---

# AsciiDoc

Check neighboring files and follow the [architecture build and file conventions](../../../../docs/architecture/README.md#render-locally). Keep chapter headings and introductions in the numbered `.adoc` files. Include topics from the matching directory in reading order. Preserve existing anchors even when headings change.

- Use `= Title` for a document title and consecutive `==`, `===` section levels. Avoid hard-coded chapter numbers when the build already numbers sections.
- Separate paragraphs, lists, and block declarations with blank lines. Use list continuation (`+`) when a block belongs to a list item.
- Use `[source,language]` with `----` delimiters for source listings. Use `|===` tables with explicit header options where needed.
- Give referenced sections stable `[[anchor-id]]` identifiers. Follow nearby `<<anchor-id>>` or `xref:` conventions for internal references. Keep links to repository sources pointed at the actual files, not hypothetical HTML pages.
- Resolve `include::` paths relative to the including document. Keep includes within the intended public document set; never include private notes, secrets, or generated logs.
- Use attributes for repeated values. Reuse chapter path attributes and topic fallbacks so links and images resolve both in the assembly and in standalone topics. Do not assume a diagram processor or remote include is available.

Render `docs/architecture/index.adoc` to `docs/architecture/index.html` with the documented command. Check warnings, heading order, tables and diagrams. Follow changed links from the assembled page; a standalone render can miss a broken include or duplicate anchor. Do not install new rendering dependencies or claim a successful render when only source checks ran. Report a missing renderer as a verification limit.
