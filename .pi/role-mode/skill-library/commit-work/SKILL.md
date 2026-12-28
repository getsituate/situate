---
name: commit-work
description: Use only when the user explicitly asks to commit changes locally. Review and stage the authorized work, split unrelated outcomes and check commit messages. A draft message or diff review is not a commit request.
---

# Commit work

Commit only on explicit request. This does not authorize a push, pull request, release or deployment. Inspect the current branch and worktree. Preserve the task worktree and branch; create a branch only if needed. Never commit feature work directly to main or master.

## Protect the index

1. Inspect `git status`, `git diff` and `git diff --cached` before staging. Use `git diff --stat` for large changes. Identify any pre-existing staged work. Never include or unstage someone else's changes. If you cannot isolate the requested changes safely, stop and ask.
2. Respect the requested grouping. Otherwise split unrelated outcomes, keeping each change with its tests and documentation. Stage only the next authorized change. Prefer `git add -p` for mixed files. Use `git restore --staged -p` or `git restore --staged <path>` only to undo your own staging.
3. Review `git diff --cached` against the intended commit. Check for private data, secrets, debug logging, formatting churn, broken links and missing third-party notices. Summarize what changed and why in one or two sentences. If the summary mixes unrelated changes, revisit the split.
4. Before committing, run relevant checks following `AGENTS.md` and the [testing guide](../../../../docs/development/testing.md). Use Volta and coordinated commands. Report failures and unavailable checks. Recheck the staged diff after any correction.

## Write the message

Follow `AGENTS.md` and the [commit conventions](../../../../docs/development/commit-conventions.md). Use a short, specific, imperative English subject. Describe observable product behavior or the actual internal change. Do not ask for a scope list or impose a subject-length limit.

A Conventional Commit prefix and scope are optional. If using the opt-in convention, follow the validator's allowed types and validate the prepared message with `node tools/commit-check.mjs --message-file <path>`. Do not install hooks or rewrite grandfathered history without permission.

```text
fix(chat): Preserve drafts when switching workspaces
```

Add a body after a blank line when the reason or prior failure is unclear. Explain incompatible changes explicitly; with Conventional Commits use `!` or `BREAKING CHANGE:`. Neither notation authorizes a compatibility break. Omit tool signatures, generated attribution and process narration.

Prefer `git commit -v` for multi-line messages. Preserve ordinary Git-generated merge and revert messages as described in the guide. Recheck a squash subject against the combined change after editing.

## Confirm the result

Check the resulting commit and remaining worktree against the authorized scope. Repeat only for remaining authorized changes. Report each final message, a brief what/why summary, staging and review commands including `git diff --cached`, and verification results.
