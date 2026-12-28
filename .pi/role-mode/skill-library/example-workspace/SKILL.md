---
name: example-workspace
description: Build, verify or package a working Situate example for a demonstration or download.
---

# Build a working example

Use an isolated workspace with synthetic data. Include only what someone needs to understand and try the example.

## Check the behavior

Change a relevant input and inspect the result in Situate. For saved work, reopen the file and verify that the change persisted without losing unrelated edits.

- **Chat:** Use an authorized model for live trials. Prepared conversations illustrate an exchange but cannot verify model behavior. To test reuse, start a [new chat with the saved note](../../../../client/app/src/user-guide/content/articles/use-a-note-in-chat.adoc).
- **Working method:** Put reusable instructions in `.situate/working-method.md` and check **Settings → Workspace context**.
- **Plugins:** Follow the [host API](../../../../client/app/src/plugins/host-api.md). Read the underlying records rather than duplicating sample data. For [scheduled work](../../../../client/app/src/user-guide/content/articles/manage-scheduled-work.adoc), verify the actual trigger and output.
- **Themes:** Use the [theme API](../../../../client/app/src/ai/plugin-design/themes.md) and check the result in **Settings → Appearance**.

## Share a copy

Package only reviewed files and required licenses. Exclude credentials, device identity, local settings, activation records and pending actions. Inspect hidden files too.

Open the exact archive in a fresh test profile after extraction. Check any **Plugins → Enable** steps and try the example. Report how to reproduce the result and what remains unverified.
