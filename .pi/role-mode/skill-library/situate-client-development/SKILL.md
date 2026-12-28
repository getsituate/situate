---
name: situate-client-development
description: Always load before Situate client work, including implementation, debugging, testing and review. Covers immediate UI feedback, concurrent edits and uncertain writes.
---

# Situate client development

## Respond immediately and confirm outcomes honestly

Acknowledge user actions immediately. For predictable, reversible changes that can be reconciled on failure, render the requested state without waiting for persistence. Announce success only after confirmation. For destructive, externally visible, or hard-to-reverse actions, show that the action is pending and wait for confirmation before displaying its result.

## Coordinate rapid changes to the same value

- Keep the latest desired value, the value being written, and the last confirmed value separate in the state shared by the affected views. Keep pending writes independent of the lifetime of a component.
- Allow one write at a time per affected value. Send explicit target values rather than toggle commands. After a successful write, save the latest desired value only if it differs from the confirmed one. Coalesce only changes whose intermediate states have no independent effect. Never coalesce actions such as sending messages.
- Keep stale reads and responses from overriding a newer intent. After a definite rejection, reconcile against the confirmed state without discarding newer input. If the write may have taken effect, read back the authoritative state before deciding what to write next. If the outcome remains uncertain, preserve the user's intent and offer recovery through the standard error flow.

For example, if the user archives a conversation and immediately restores it, move it back to the active list immediately. Wait for the archive write to settle before deciding whether a restore write is needed. A late archive confirmation must neither move it back into the archive nor announce an obsolete result.

Keep this coordination in the state owner. Extract a shared helper when multiple callers need the same guarantees; keep validation, conflict policy, and recovery specific to each action. A client-side queue does not resolve conflicts between independent writers; enforce those rules at the authoritative write boundary.

## Verify the visible and stored results

When changing this behavior, test rapid opposing actions with controlled write completion, stale reads and relevant failures. For example, hold the archive response until the user requests restore. A confirmed archive needs a restore write; a definite rejection that leaves the conversation active needs none. If the acknowledgment is lost, verify that readback precedes any further write. Check the visible state throughout, the final stored value and any success announcement.
