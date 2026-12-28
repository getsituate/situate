---
name: example-workspace
description: Build, verify or package a working Situate workspace for a demo or download. For a still image alone, use capturing-user-guide-screenshots.
---

# Build a working example

Use an isolated workspace with synthetic data. Start with the minimum records needed to try the task. Keep supporting history out of the opening view unless it changes the decision.

## Check the behavior

Change an input and inspect the result. If prior notes matter, keep the request fixed and correct one fact in the test copy. Does the answer change? If the only evidence disappears, does the answer reflect that uncertainty? Reopen saved work and check that unrelated edits survived.

- **Chat:** Use an authorized model for live trials. Prepared conversations illustrate an exchange but cannot verify model behavior. To test reuse, start a [new chat with the saved note](../../../../client/app/src/user-guide/content/articles/use-a-note-in-chat.adoc).
- **Working method:** Put reusable instructions in `.situate/working-method.md` and check **Settings → Workspace context**.
- **Plugins:** Follow the [host API](../../../../client/app/src/plugins/host-api.md). Read the underlying records rather than duplicating sample data. For [scheduled work](../../../../client/app/src/user-guide/content/articles/manage-scheduled-work.adoc), verify the actual trigger and output.
- **Themes:** Use the [theme API](../../../../client/app/src/ai/plugin-design/themes.md) and check the result in **Settings → Appearance**.

## Share a copy

Package only reviewed files and required licenses. Exclude credentials, device identity, local settings, activation records and pending actions. Inspect hidden files too.

Extract the archive into a fresh test profile. Check any **Plugins → Enable** steps and try the task from that copy. Distinguish what works locally from what needs a live connection or remains unverified.
