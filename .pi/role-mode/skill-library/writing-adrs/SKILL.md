---
name: writing-adrs
description: Draft, review, or supersede an architecture decision record (ADR) for a lasting technical choice, not a routine change or progress update.
---

# Architecture decision records

Use an ADR when a technical choice has lasting consequences and its reasoning will matter later. Do not create records for routine edits or to meet a target count. Inspect existing records before allocating an ID or selecting a format.

Write `ADR-NNNN-title.adoc` in `docs/architecture/09-architecture-decisions/`. Use [arc42 chapter 9](../arc42-chapter-09-architecture-decisions/SKILL.md) for integration. Check that the [decision index](../../../../docs/architecture/09-architecture-decisions.adoc) lists the record with the same status and includes it in the assembled document.

A compact record should identify:

- A stable ID, descriptive title, date, and decision status.
- The problem, evidence, relevant requirements, and constraints.
- Real options considered and criteria that distinguish them.
- The proposed or accepted choice and its rationale.
- Costs, risks, limitations, and consequences, including operational effects.
- Related decisions, affected views, and verification needs where useful.

Keep alternatives honest; do not invent weak options to justify a preferred answer. Link detailed design instead of embedding an entire specification in the record.

Use `proposed`, `accepted`, `rejected`, `deprecated`, or `superseded` as appropriate, following existing conventions. Record acceptance only after an authorized decision. Accepted means chosen, not necessarily implemented or tested; track implementation evidence separately when needed.

Preserve the reasoning of accepted decisions. For a substantive replacement, create a new record and link both directions, updating the old status without rewriting its history. If only part changes, name the replaced provision and what still applies in both the record and index. Editorial corrections may preserve meaning. Bring changes to business scope, spending, or commitments back to the user before treating them as approved.
