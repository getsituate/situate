---
id: REQ-0045
type: requirement
title: Create a local workspace at a chosen storage location
status: approved
priority: must
area: Control and trust
goals: [GOAL-0001]
---

## Description

Users must be able to create a local workspace from the [workspace entry window](REQ-0044-select-and-remember-workspaces.md) by entering a name and choosing a parent storage directory. Situate proposes a changeable parent directory and shows the complete resulting workspace path before confirmation. Creation makes a new subdirectory named for the workspace rather than converting the selected parent directory into a workspace.

On desktop, the workspace overview offers the workspace list and creation and opening actions. Choosing **Create a workspace** starts the fullscreen Astra welcome. Completion or **Skip intro** proceeds directly to the creation form, without another workspace-choice screen. Reduced motion bypasses the welcome immediately. Cancelling before creation returns to the overview.

Only confirmation creates the workspace. On success, Situate remembers its location and opens its setup flow. The workspace follows the [portable directory boundary](REQ-0038-copy-portable-workspaces.md). Before proceeding, users must connect through a provider and authentication method defined in [REQ-0015](REQ-0015-connect-user-provided-models.md) and verify that the selected model replies to a real request through that connection on this device. The check sends no workspace content. A failed check offers recovery options and leaves the workspace and saved progress intact. There is no bypass into initial manual use.

After the check, **How Situate works** shows five examples that users can browse or skip. The optional **About you** text is saved as editable, descriptive workspace context separate from confirmed working rules. **Finish setup** ends setup and opens a regular chat, playing the existing finale once unless reduced motion is enabled. Setup does not require synchronization, a working-method proposal, import or a tutorial. It does not start work automatically, and it has no **Finish later** or **Skip for now** action. The [onboarding foundations](../foundations.md#onboarding-and-contextual-learning) define First steps in chat and the scope of portable progress.

New app-owned workspaces in **Documents — Situate** on iOS follow the same setup sequence as desktop. iOS goes straight to the creation form without the desktop welcome. Incomplete setup from an earlier iOS beta resumes the original guided conversation on iOS.

Established workspaces open normally. This includes earlier workspaces that were entered or completed, even if some older guidance was unfinished. Their data remains intact. For a genuinely incomplete legacy workspace on desktop, Situate offers to create a new workspace without transferring content. The old folder and its workspace entry stay in place. Unreadable state goes to recovery rather than being discarded or treated as incomplete. [REQ-0069](REQ-0069-preserve-workspace-version-compatibility.md) still governs released workspace formats. After entry, unavailable AI prevents AI work but does not block reading or manually editing local content under [REQ-0008](REQ-0008-local-content-availability.md).

Creation assigns a new random opaque workspace identifier and stores it in portable workspace metadata. It does not require an account or a synchronization service. The identifier remains stable through later synchronization, transfer and restoration and supplies the workspace context for [diagnostic events](REQ-0064-record-client-diagnostic-events.md). It is not derived from the workspace name, path or user identity.

If the target directory already exists, Situate must not overwrite it or silently reuse it for creation. Users can choose another name or parent directory, or open an existing Situate workspace at that location through the separate opening action.

## Rationale

Users need to understand where their personal organizational content will be stored. Guided setup requires connected AI, but neither a synchronization service nor a content import. A new, explicitly named directory keeps creation distinct from opening or importing existing content.

## Source

Private workspace-entry and creation clarification conversation; date not recorded, not publicly available. Name and parent-directory selection, target-path preview, creation of a new subdirectory, remembering and opening the result and protection of existing directories were confirmed. Priority was confirmed as must-have.

Private onboarding scope clarification; date not recorded, transcript not publicly available. Required AI connection before guided setup, no initial manual-use bypass, retained progress and optional synchronization/import were confirmed.

Private diagnostic workspace-identity clarification; date not recorded, transcript not publicly available. A random workspace identifier generated during creation and retained with synchronized workspace metadata was confirmed.

## Acceptance criteria

The four setup steps, First steps and Workspace context apply to desktop and app-owned iOS workspaces. The welcome and choice of parent directory are desktop features.

- On desktop, startup shows the normal workspace overview. Only choosing Create a workspace starts the fullscreen welcome; completing or skipping it opens creation directly, and reduced motion reaches creation without delay.
- The creation form and subsequent setup use a shared setup frame with four steps: **Create a workspace**, **Connect AI**, **How Situate works**, and **About you**. All five example pages belong to the third step.
- The wordmark, progress indicator, task card and navigation stay in place as users move between steps. Long content scrolls within the card. Wide desktop windows show the paper garden and Bend beside the card. On iOS and in narrow desktop windows, the wordmark is centered and Bend appears only during forward transitions between steps. The checkmark and sparkles accompany Bend, including after workspace creation or editing. With reduced motion, the next step appears immediately.
- Closing and reopening a workspace with incomplete current setup resumes saved progress without repeating the welcome or creation.
- The creation flow accepts a workspace name and offers a proposed parent directory that the user can change.
- Before confirmation, the user can see the complete path of the subdirectory that will be created.
- Successful confirmation creates the workspace in that new subdirectory, opens it and remembers its location in the workspace list.
- Each newly created independent workspace receives a distinct random opaque identifier in its portable metadata, without needing an account or synchronization setup.
- Cancelling before confirmation does not create a workspace and returns to the normal workspace overview.
- An existing target directory is not overwritten, converted or silently reused by creation; the user can revise the target or use the separate opening action for an existing Situate workspace.
- A creation failure is reported rather than presented as a successfully created workspace.
- Immediately after creation, users connect AI under REQ-0015. Setup advances only after the selected model replies to a real check that sends no workspace content. Failure leaves the workspace and progress available for retry or a connection or model change.
- A copied or synchronized incomplete workspace resumes from saved progress once AI access is verified locally. Another device's connection or interrupted request does not transfer.
- Users can go back and forward through setup without recreating the workspace, losing the description or repeating a successful check for unchanged access. Going back from AI access restores the creation form with the current name, folder and accent color. Users can change all three. Continuing updates the same workspace and preserves its files and AI connection. An existing destination is never overwritten. Cancelling a change of provider returns to the existing model selection.
- **How Situate works** shows five requests and their illustrative results: save a note, create tasks, use notes and tasks together, find time in a connected calendar and build a custom plugin. Each page starts with the request. The examples perform no actions. **Skip** takes users from any example to **About you** without skipping the connection check.
- Users can leave **About you** blank. Saved text survives reopening and remains editable without changing confirmed working rules.
- Setup has no **Finish later** or **Skip for now** action. Users can complete it without synchronization, a proposed working method, an import or a tutorial. Completing setup starts no automatic work.
- **Finish setup** opens a regular chat after the existing finale on first entry, or directly with reduced motion. Reopening does not replay the finale or show a setup continuation.
- **First steps** initially shows the working-method guide and notes import together. Either can be started first. After the working-method handoff, if there is no saved task, the task guide, notes import and theme are offered together when still available. The next eligible step is visible without opening **More suggestions**. Users can try steps out of order or dismiss them individually without starting them. When none remain, the regular chat greeting returns. **Settings > Appearance** controls visibility of remaining suggestions. Visibility, dismissals and started drafts persist per workspace across reopening, copying and configured synchronization.
- The task guide highlights the composer without filling or sending it. A saved workspace task makes the task-view draft available even if the task guide was never opened. The task-view, plugin exploration and theme drafts open in plugin development mode. Drafts remain editable and unsent.
- The guide explains working rules before pointing to **Settings → Workspace context → Working method**. The chat handoff does not create an empty file or overwrite existing contents or drafts. Dismissing the guide before the chat handoff leaves the step available.
- Earlier workspaces that were entered or completed open normally with their data intact. On iOS, unfinished legacy setup resumes without replacing the workspace. On desktop, Situate offers fresh creation for genuinely incomplete legacy setup, with no transfer, deletion, overwrite or removal of the old workspace from the list.
- Unreadable setup state is reported through recovery, without resetting or discarding it.
- After entry, AI unavailability blocks AI work but not reading or manually editing existing local content.

## Open questions

- Which parent storage directory should be proposed initially?
- Should later creation flows propose the last-used parent directory?
- Which naming rules and explanations apply to invalid names on each supported platform?
- How are partially created directories handled after an interrupted or failed creation?
- Which platform-specific storage selection constraints apply on mobile devices?
