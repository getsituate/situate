# Copy import

Establish the source, scope and destination. If an export is needed, check available access and automate it where possible. Look for suitable utilities locally or on the web. Leave account authorization to the user and keep credentials out of chat. Ask for a manual export only when automated access is blocked.

Leave originals unchanged. Write a one-time converter as needed. If intermediate files help, keep scripts, mappings, converted Markdown and extracted attachments in a private temporary directory outside the workspace. After confirming the transfer, remove only your temporary files. Keep user exports and backups.

Agree with the user which source markers distinguish tasks from ordinary checklists. Convert notes and tasks to Situate Markdown. Preserve titles, body text, links and all metadata, including unknown and nested fields. Copy actual attachments with their names and relative paths. Update links when paths change.

Give copied tasks fresh IDs using `- [ ] Task title <!-- situate-task-id: null -->` with same-line YAML metadata. Preserve field meanings and the original status marker, including `[-]` for cancellation. Retain and report malformed metadata or unsupported states. Leave affected copies unpublished if conversion would lose meaning or compromise task identity.

Prepare destination folders and publish new copies through versioned workspace tools: `write` for one text file or `create_batch` for multiple files or attachments. Use `sourcePath` for prepared files, including extracted binaries.

Even on a batch error, keep copies confirmed in `files` and inspect partial results before resuming. A planned ID in `identityMap` does not prove publication. Retarget task links with revision-checked edits only after confirming the target ID in saved text or by reading the published copy. Never replay uncertain writes.

Compare confirmed destinations with the source. Report what transferred, missing or blocked files, unresolved links and uncertain outcomes in chat. Save a report only on request.
