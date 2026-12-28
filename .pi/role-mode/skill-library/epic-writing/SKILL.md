---
name: epic-writing
description: Draft a GitHub parent issue when several independently mergeable issues need shared scope or coordinated completion. Use a standalone ticket for one deliverable.
---

# Epic Writing

Create an Epic only when:

- the outcome requires multiple independently mergeable issues;
- the children need shared context or coordinated completion; and
- the parent remains useful even if priorities or child scope change.

If one issue suffices, recommend a standalone Task or Bug using [ticket writing](../ticket-writing/SKILL.md). If several issues need no coordination, leave them independent.

## Define Only Current Knowledge

Capture:

- the current problem and intended outcome;
- approved scope and applicable decisions;
- the smallest meaningful delivery boundary;
- known children, what each delivers and any real blockers;
- explicit completion criteria.

Do not invent dates, owners, estimates, targets, milestones, hypotheses, KPIs, go/no-go thresholds, phases, or non-functional requirements. Include one only when it already exists, the user requests it, or a concrete decision depends on it.

## Child Issues

Each child must be independently mergeable and safe to retain permanently. Split by coherent user or operational outcome, not by controller/service/database layer. Keep required security, data integrity, failure handling, migration safety, user-facing truth, tests, and as-built documentation with the behavior they govern.

Research or decision children are valid only when they are independently useful and behavior-neutral. Do not add dormant production code or speculative flags to manufacture slices.

## GitHub Modeling

Publishing requires explicit authorization. Verify the exact repository before any write and prefer the GitHub CLI (`gh`). Drafting an epic does not authorize publishing it.

- Inspect the repository's supported issue types, fields, labels, and conventions before choosing metadata; do not assume an Epic type or Priority field exists.
- Use native parent/sub-issue relations and directional dependencies when supported and warranted by real execution constraints.
- Set existing labels and assignees only when requested or established by the repository's workflow.
- Do not duplicate native metadata in prose.

## Lean Template

In a draft, list proposed children and dependency directions separately from the issue body so the user can review the split. When publishing, verify the resulting relationships before reporting them as set.

```markdown
## Problem

[Present problem and affected audience or operation.]

## Outcome

[Coherent result this Epic coordinates.]

## In scope

- [Approved capability or workstream.]

## Out of scope

- [Likely scope expansion that is not part of this outcome.]

## Completion criteria

- [ ] [Observable result across children and how to verify it.]
- [ ] [Intended child issues are complete.]

## References

- [Applicable product decision, architecture issue, evidence, or design.]
```

Add success measures only when a real baseline, target, owner, and decision rule exist. Add milestones only when a stakeholder decision or external dependency requires a checkpoint; ordinary task completion is not a milestone.
