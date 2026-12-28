---
name: interaction-states-pass
description: Check what users see and can recover after an action, including pending, interrupted, failed and uncertain outcomes.
---

# Interaction states pass

Identify the task and surface. Determine whether the request is review-only or includes edits. Read the relevant behavior requirements before proposing states.

Map each meaningful action to its precondition, visible response, next state and available recovery. Examine only applicable states: empty, editing, pending, success, partial result, failure, cancellation, offline or uncertain outcome.

Check:

- Can the user tell what is happening and which context is affected?
- Are unavailable actions explained rather than merely dimmed?
- Does interruption preserve appropriate work without claiming impossible rollback?
- Are retry and duplicate-action risks visible where consequences matter?
- Are proposed actions, authorized work and completed effects distinguishable?
- Is keyboard focus preserved or deliberately moved after changes?
- Do assistive technologies receive meaningful status updates?

For AI, plugins and synchronization, consult the catalog for approval, reversal, lifecycle and conflict boundaries. If an external request times out after dispatch, check whether the UI distinguishes missing confirmation from confirmed failure before offering a retry. Do not imply that stopping a process undoes an external effect, that a simulated result is confirmed, or that UI controls establish a security boundary.

For a rejected action in an otherwise usable view, check the [error placement and recovery rules](../../../../design/brand/docs/layout-and-components.md#error-placement-and-recovery). A capacity limit should produce the standard error dialog after the attempt, not a disabled action. Keep field validation beside the field and use the general error screen when the view cannot open.

Return prioritized findings with the triggering action, expected and observed behavior, evidence and recovery consequence. Mark speculative risks as hypotheses. Do not add every possible state or a new recovery policy by default.

If changes are authorized, keep them within the surface and verify the affected transitions. Report untested states and unresolved product decisions separately.
