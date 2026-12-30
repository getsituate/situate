---
id: REQ-0013
type: requirement
title: Synchronize tasks, notes, documents, plugins and chats across devices
status: approved
priority: must
area: Platforms and synchronization
goals: [GOAL-0001]
---

## Description

Users must independently configure each workspace to use no synchronization, the official Situate service or a custom synchronization plugin. When configured, synchronization covers the workspace's tasks, notes, documents, plugins and chats across the user's connected devices and platforms. The built-in service serves one person's devices, not collaboration between users in a shared workspace; custom plugins do not create first-class collaboration, roles or merging guarantees.

With connectivity and synchronization configured, synchronization runs automatically while the workspace is open, without requiring a save, commit or manual synchronization action. Opening a workspace immediately permits use of existing local content while synchronization proceeds in the background. Visible synchronization state indicates that remote changes may still be pending; content not yet local remains subject to initial synchronization.

When the user closes the last window of a workspace with synchronization configured and unsynchronized changes, Situate must first try to synchronize without prompting. If synchronization succeeds within a short grace period, closure proceeds without a synchronization prompt. If changes are still pending, Situate must explain this and offer to keep waiting, close now, or cancel closing. Waiting keeps the workspace open until synchronization succeeds; offline operation, unresolved conflicts and failures must not be presented as completion. Closing now preserves local changes for the next reopening and stops synchronization on closure. Closing a workspace never leaves synchronization running, even if other workspaces remain open; reopening resumes it if configured. Local-only workspaces do not require synchronization before closing. [Workspace lifecycle](REQ-0037-keep-workspaces-independent.md) separately offers cancellation of closure or abort-and-close for active actions. Cancelling closure leaves normal synchronization in place. If closure proceeds, synchronization choices remain applicable to all retained local changes; choosing to abort active actions does not choose how to handle pending synchronization. Workspace lifecycle also governs automation and external-change detection. On mobile, switching the active workspace leaves the previous workspace open and does not itself stop its configured synchronization, subject to operating-system limits. Automatic reopening of last-open workspaces at startup follows the same synchronization rules as manual reopening.

A published workspace state includes all portable files, settings, conversations, drafts and plugin content in one Git history. The service may see published commit IDs to identify the requested range. It must not see commit messages, private intermediate history, paths or file contents in plaintext. Device-local settings and runtime state stay outside the portable tree.

Ordinary workspace content remains locally available as plaintext files for reuse without Situate. This does not apply to separately protected credentials.

The official Situate synchronization service must use end-to-end encryption. Neither the synchronization service nor Situate as its operator may decrypt synchronized user content. Plaintext processing of content authorized for an AI request through the [managed AI router](REQ-0016-managed-ai-access.md) is a separate data flow and must not give the synchronization service access to plaintext or decryption keys.

Synchronizing a plugin does not mean it can run on every destination platform. Deliberate platform restrictions remain visible in accordance with [REQ-0014](REQ-0014-plugin-platform-compatibility.md).

[Local availability of stored content](REQ-0008-local-content-availability.md) and its [reuse without Situate](REQ-0009-reuse-stored-content.md) remain intact. Synchronization does not require complete copies of all external sources that are merely connected. [Connected document search](REQ-0055-search-document-content.md) must not require all external originals on the querying device. The optional [managed document storage area](REQ-0062-synchronize-managed-document-storage.md) is a separate, deferred could-have; it does not change this requirement's must-have priority or initial replication of workspace content.

Users may write their own synchronization plugins, including transfer of the complete workspace directory with the managed Git repository and other internal files, or Git-server-based transfer. Plugins supply storage access and transport; the core retains responsibility for versioning, conflict handling and file/history recovery for every transport. Directory transfer is not inherently consistent: uncontrolled directory or Git-internal modifications can corrupt a repository, and this risk must be visible. [Repository corruption recovery](REQ-0022-explain-note-changes.md) is distinct from resolving a merge conflict in a valid repository. No particular Git host or storage provider is selected for the official service.

External modifications by other programs must be detectable and incorporated under [external editing](REQ-0009-reuse-stored-content.md). This does not promise arbitrary external writes to encrypted official storage or universal remote-edit interoperability. Alternative plugins determine content encryption and may store ordinary content unencrypted at the user's choice. The official service's encryption guarantee does not extend to them.

AI provider connections, credentials, endpoint addresses, selected access, default models and conversation-specific model selections are device-local settings scoped to their workspace under [REQ-0015](REQ-0015-connect-user-provided-models.md). They remain outside the portable workspace directory and its histories and are excluded from both official and custom synchronization. There is no provider-dependent exception for shareable keys or tokens. New devices configure their own access; synchronization neither populates nor replaces their AI configuration. Provider secrets remain in device-local OS secure storage, not in encrypted records uploaded to Situate-operated servers. Local-only use and custom synchronization require neither a Situate recovery key nor a portable credential vault.

Synchronized conversations retain their content, not per-message provider/model attribution, operational connection settings or the model selection for subsequent requests. Continuing on another device uses that device's selected access. [Managed Situate AI](REQ-0016-managed-ai-access.md) is available through account entitlement and separate device sessions, not through synchronization of user-provided credentials. Its availability does not change a device's selected access.

New devices using the official service sign in and obtain authorization and key material for each workspace through an existing authorized device or that workspace's recovery key. Each officially synchronized workspace has its own user-held recovery key. The key does not unlock any other workspace, including those under the same account. Account login alone does not unlock encrypted content. Recovery does not restore device-local AI configuration or credentials, replace provider authorization or establish a provider session on a new device. Key hierarchy, formats and provisioning protocols remain design decisions; QR-assisted device authorization is a candidate interaction, not a chosen protocol.

Before first enabling official synchronization for a workspace, users must save or print its recovery key and confirm that it is secured. Local use remains available without this step. Situate shows the newly generated key during setup or replacement, explains the consequences of losing it and recommends keeping a copy apart from synchronized data. The initial pilot shows the key without PDF export. PDF export for the regular release is available only while the newly generated key is shown. Once that flow ends, Situate cannot show or export the key again and does not retain a copy it can reveal. Neither plaintext recovery material nor usable decryption keys may become accessible to the service or operator. Support must never receive passwords or recovery keys.

A device that can already decrypt the workspace can replace its recovery key without the previous key. The replacement takes effect only after the user confirms that the new key is secured and the change succeeds. If the attempt is cancelled or fails before taking effect, the previous key remains valid. After successful replacement, the previous key no longer recovers the workspace through the current service state. Replacement does not change recovery for any other workspace. No extra application lock, separate password or routine biometric prompt is required by default for ordinary use. OS storage access restrictions still apply. Without a usable local copy, an authorized device or the workspace's recovery key, Situate cannot recover the encrypted server content.

If no usable key access remains, users may explicitly choose a local plaintext workspace as the starting point for a new encrypted synchronization state. This is a synchronization restart, not recovery of the old encrypted server content. The choice must explain that remote-only changes cannot be recovered without the old keys. Replacing the old server copy requires a fresh email code for this restart and a separate final confirmation. The old copy remains active until the first publication of the new copy succeeds. During the pilot, the new copy can temporarily use extra space up to the size of the old copy, capped at 1 GB. After replacement the ordinary account limit applies. Other devices retain their local data and must reconcile with the new state rather than silently overwrite it with an old one. Without key access or a usable local copy, Situate cannot recover the content. Thirty-day retention and separate recovery of the old encrypted synchronization state after such a restart are deferred together; no such recovery window is promised.

Non-conflicting file edits merge automatically. If ordinary text or binary versions cannot safely be combined, Situate keeps both. The local file stays at its current path and the incoming version gets a recognizable, unused name. Keeping both does not require confirmation or pause synchronization once both versions are durably preserved. A notice identifies the files so the user can compare or reconcile them later. Manual reconciliation must work without AI. A result proposed in chat requires the user's approval before it is applied.

If a file changes during integration, Situate rechecks the current versions rather than overwriting the intervening edit. If it cannot safely retain the versions, it reports what prevented integration, keeps local work available and does not report the exchange as complete. Other workspaces remain unaffected.

The same rule applies to chats and plugins. Keep independent continuations as separate chats. Keep incompatible plugin changes as [disabled copies](REQ-0033-stage-and-activate-plugin-changes.md#data-formats-and-synchronized-changes), including conflicting configuration. If one device deletes an item while another changes it, preserve the edit in a copy without undoing the deletion. Retain the histories. Repeated attempts and other devices must recognize the same copy. Let users open the affected items from a dismissible notice; they need not reconcile the copies to continue syncing.

Synchronization performs no additional semantic conflict checking. A rare accidental UUID-generation collision may be reported as an error without special recovery. This is distinct from the user-directed, versioned repair of externally copied IDs when an ambiguous reference is used under [REQ-0035](REQ-0035-preserve-file-and-task-identity.md).

Completed conversational turns can be continued on another device as described in [work-state preservation](REQ-0011-work-on-topics-in-parallel.md). Current content and full history initially replicate to every connected device under [local availability](REQ-0008-local-content-availability.md).

## Rationale

Users should be able to use their tasks, notes, documents, extensions and conversations on multiple devices without manually transferring or separately maintaining this content.

## Source

Private requirements elicitation conversation; date not recorded, transcript not included. Topics: a synchronization service for all notes, plugins and chats; its role as a future paid offering; explicit confirmation as a must-have requirement.

Private product-scope clarification conversation; date not recorded, transcript not included. Task and document management were confirmed as core capabilities whose content must be available across the user's devices through synchronization. Jointly managed content within Situate was excluded.

Private architecture-constraints clarification conversation; date not recorded, transcript not included. End-to-end encryption and the operator's inability to decrypt synchronized user content were confirmed as mandatory, separately from authorized AI processing.

Private architecture strategy clarification, 2026-09-29; transcript not included. Replaceable synchronization transport, core-owned merging, official-service encryption and recovery and full initial replication were confirmed.

Private content and workspace architecture clarification, 2026-09-29; not publicly available. Independent per-workspace synchronization choice, open-workspace-only operation and the distinction between personal built-in scope and custom extensibility were confirmed.

Private synchronization clarification, 2026-09-30; not publicly available.

Private mobile lifecycle and startup clarification; date not recorded, not publicly available. Switching active workspaces leaves configured synchronization eligible to run under operating-system limits; automatic reopening follows existing synchronization rules.

Private document-management prioritization conversation; date not recorded, transcript not included. Managed document storage and on-demand file synchronization were deferred separately from workspace synchronization.

Private synchronization recovery clarification; not publicly available. The recovery key belongs to one workspace. Users can save or export a newly generated key, then replace it when needed rather than reveal it again. Saved-material confirmation, PDF export and no default additional application lock remain part of the recovery workflow.

Private multi-device AI configuration clarification; date not recorded, not publicly available. AI configuration, credentials and future model selections remain device-local for every synchronization mode; conversation content remains synchronized without per-message provider/model attribution. Managed AI entitlement is separate from device-local access selection.

Private synchronization architecture decision, 2026-12-16; not publicly available. See ADR-0031 in the architecture decision index.

## Acceptance criteria

- Two workspaces can use different synchronization choices, including no synchronization, without changing each other's settings.
- A workspace with no synchronization remains usable locally and can close without a synchronization prerequisite.
- With connectivity and configured synchronization, an open workspace synchronizes changes automatically without a save, commit or manual synchronization action.
- Opening a workspace makes existing local content immediately usable while background synchronization runs; visible state indicates when remote changes may be pending.
- Closing the last window with unsynchronized changes first attempts synchronization without prompting. Success within the grace period closes the workspace without a synchronization prompt; otherwise, the user can keep waiting, close now with changes retained for reopening, or cancel closing.
- Synchronization before closure keeps the workspace open until success. A pending transfer or failure to preserve changes is not completion. A retained conflict copy does not prevent completion.
- Closing a workspace's last window stops its synchronization; another open workspace's configured synchronization continues, and reopening the closed workspace resumes its configured synchronization.

- Tasks and documents stored on one connected device become available on another after successful synchronization; changes are also synchronized.
- Notes saved on one connected device become available on another after successful synchronization; changes are also synchronized.
- Plugins are synchronized between connected devices. Their stated platform restrictions remain visible on the destination device.
- Saved chat histories, including new messages, become available on other connected devices after successful synchronization.
- Synchronization works between different supported operating systems, not only between devices on the same platform.
- Content already available locally remains readable and manually editable when the synchronization service is unavailable.
- For the official service, connected devices can decrypt synchronized content, while inspection of service storage, traffic handling and operator-accessible key material demonstrates that the service and its operator cannot decrypt that content.
- Custom plugins can transport a complete workspace directory, including the managed Git repository and other internal files, or use Git-server-based transfer; versioning, conflicts and file/history recovery remain core responsibilities.
- Users are informed that uncontrolled directory or Git-internal modifications can corrupt history; directory transfer is not presented as inherently consistent.
- Independent changes merge automatically. Changes that cannot be combined safely remain available as separate files, chats or disabled plugins. Sync continues after durable preservation, even if several kinds of content diverged. Retrying creates no further copies.
- When ordinary text or binary versions cannot safely merge, both become available under distinct names without confirmation. The local file keeps its path and existing valid live references do not silently switch to the copy. A name already in use is not overwritten.
- After both versions are durably retained, synchronization continues and a notice identifies the preserved files. Users can reconcile them without AI, and any combined result suggested in chat requires approval before application.
- An edit made between checking and applying a received file is neither overwritten nor mistaken for the checked version. The next attempt uses the current file state.
- If versions cannot be safely preserved, the affected workspace remains editable, the exchange is not reported as complete, and other workspaces continue independently.
- For every synchronization mode, provider credentials remain in device-local OS secure storage scoped to workspace and device. Neither synchronization payloads nor the portable directory and its histories contain operational AI configuration or provider credentials.
- Connecting, modifying or removing AI access on one device produces no synchronization change to another device's connections, addresses, selected access, defaults or conversation overrides.
- A newly synchronized workspace without local AI access offers device setup while content remains usable; it is not reported as a failed connection or synchronization error. No shareable provider key is transferred as an exception.
- Local-only use and custom synchronization do not require official-service recovery setup or a portable credential vault.
- Conversation synchronization preserves content without transferring per-message provider/model attribution or next-request selections. A receiving device keeps its independently selected provider and model.
- Workspace recovery restores synchronized content without provisioning device-local provider credentials or AI settings.
- A new device can be provisioned for a workspace through an existing device authorized for that workspace or its recovery key. Account login alone does not unlock encrypted content.
- The recovery key for one workspace cannot recover another workspace under the same account.
- Official synchronization cannot start for a workspace until the user confirms that its recovery key has been secured. During setup or replacement, Situate shows the newly generated key, explains the consequences of losing it and recommends keeping it separate from the workspace. The initial pilot does not export a PDF; the regular release offers PDF export while the key is shown. After the flow ends, the app cannot reveal or export that key again.
- A device with decryption access to the workspace can replace its recovery key without the previous key. An attempt cancelled or failed before activation leaves the previous key valid. After successful replacement, only the new recovery key recovers the workspace through the current service state; other workspaces' keys remain valid.
- Ordinary use does not require an extra Situate password, app lock or routine biometric prompt. The app handles OS secure-store denial without persisting plaintext secrets.
- Without usable local data, an authorized device or the recovery key, the service cannot recover encrypted content; account-password reset is not presented as content recovery.
- A synchronization restart can use a selected local workspace when old key access is unavailable. The user sees the risk of losing remote-only changes, verifies a fresh email code bound to that restart, and confirms replacement separately. Until the new copy's first publication succeeds, the old copy remains active. Local data on other devices is retained and their old sync state cannot silently overwrite the new one.
- When a pilot restart would otherwise exceed the account limit, only the new copy can temporarily use extra space, up to the size of the old copy and no more than 1 GB. Cancellation, expiry, failure and competing restarts do not replace the old copy or create an enduring quota increase.
- A password reset or support interaction does not bypass end-to-end encryption or expose recovery secrets to the operator.
- Publication advances an exact predecessor. Concurrent offline work can preserve both Git parents without creating two current online heads.
- An unchanged check or small edit does not require replaying the complete history. Accumulated counts of commits, publications or historical paths do not end synchronization. Large transfers can resume in bounded steps.
- An intensive five-year workspace remains editable during background synchronization. Measure interaction latency separately from initial replication and recovery.
- Authorized plaintext processing through the AI router does not expose content or decryption keys to the synchronization service.

## Open questions

- How are conflicting structural changes, such as a directory move versus a deletion, represented without losing either history?
- How are plugin dependencies represented and handled across synchronized changes?
- How does a conflict copy indicate its origin in the filename while remaining portable and distinct from existing sibling files?
- What synchronization batching cadence and performance limits are appropriate?
- How are synchronization state and close decisions presented, including notification prominence and dialog placement?
- How are access rights and external sources reachable only from one device represented on other devices?
- What requirements apply to freshness, transfer time and device authorization?
- Which protocols create and provision keys, authorize or revoke devices, and rotate keys without exposing them to the operator?
- How does workspace recovery interact with content-key rotation, concurrent replacement attempts and historical backups?
- How does Situate confirm that users have secured a newly generated recovery key?
- How is a consistent synchronization representation produced for active conversation metadata and history?
- What protection and retention rules apply to publication metadata and old encrypted packs after repacking?
