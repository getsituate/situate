# Copy import

Establish the source, scope and destination. If an export is needed, check available access and automate it where possible. Look for suitable utilities locally or on the web. Leave account authorization to the user and keep credentials out of chat. Ask for a manual export only when automated access is blocked.

Leave originals unchanged. Write a one-time converter as needed. If intermediate files help, keep scripts, mappings, converted Markdown and extracted attachments in a private temporary directory outside the workspace. After confirming the transfer, remove only your temporary files. Keep user exports and backups.

Agree which source markers identify tasks rather than ordinary checklists. Convert notes and tasks to Situate Markdown. Preserve titles, body text, links, attachment names and relative paths, and all metadata including unknown and nested fields. Update links for changed paths. Preserve task meanings and statuses including `[-]`; retain and report malformed metadata or unsupported states.

Publish through versioned workspace tools: `write` for one text file or `create_batch` for multiple files and attachments. Prepare destination folders and use `sourcePath` for prepared files, including extracted binaries. For copied tasks use `- [ ] Task title <!-- situate-task-id: null -->` with same-line YAML metadata. Retarget task links with revision-checked edits using IDs from saved text or published files.

Compare confirmed destinations with the source. Keep successful copies and inspect partial results before resuming. Report missing files, unresolved links and uncertain outcomes in chat; save a report only on request.
