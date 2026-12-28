---
name: requirements-clarity
description: Resolve ambiguity in a current implementation or operations request when plausible readings change behavior, scope or safety. Skip routine choices settled by repository conventions.
---

# Requirements Clarity

Check the request against the relevant code, tests, issue, PDR, ADR and nearby conventions. If the behavior already exists, cite the evidence and leave it unchanged. Do not ask for decisions the repository already makes.

## Decide whether to proceed

- Separate facts from assumptions. Name the observable difference between plausible interpretations. If nothing material changes, proceed.
- If a conservative choice is safe and reversible, state the assumption, the evidence for it and what remains out of scope. Proceed without waiting.
- Otherwise ask one consolidated round of questions. Give the consequence of each option and continue from the answers. Escalate only decisions that belong to a product or architecture owner.

For example, “clean up old builds” might mean deleting local build output or removing published releases. If the target is unresolved, ask which artifacts and retention policy apply before deleting anything. A request to clarify scope does not authorize deletion.

## Scope Guard

- Current requirements define the scope; possible future needs do not.
- Do not ask about performance, scale, compatibility, configurability, extensibility, analytics, rollout, or additional channels unless the current task or repository evidence makes that concern applicable.
- Do not invent edge cases. Include only cases implied by supported inputs, current invariants, reproduced failures, or credible safety risks.
- Do not create a PRD, planning file, issue, roadmap, phases, estimate, or success metric unless the user explicitly requests that artifact.
