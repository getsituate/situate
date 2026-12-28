---
name: arc42-chapter-02-architecture-constraints
description: Identify and review binding limits on design or delivery in arc42 chapter 2. Distinguish constraints from desired outcomes, preferences and proposed solutions.
---

# Architecture constraints

Before asking stakeholders, check `requirements/data/foundations.md`, catalog entries, decisions and applicable policies or contracts. Ask which otherwise feasible choice each restriction rules out. An outcome belongs in chapters 1 or 10; a solution chosen within those limits belongs in chapter 4 or 9. A technology preference alone binds no one.

The CEO clarifies commercial, budget, organizational, governance and legal limits. The CTO clarifies technical and operational restrictions and consequences. Legal, licensing and residency claims need specific evidence and appropriate expert review. A regulatory label alone establishes no obligation.

Use the [discovery checklist and stakeholder interviews](references/checklists.md) to check for implicit restrictions, including mandatory conventions. In `docs/architecture/02-architecture-constraints/`, group applicable restrictions by impact and topic, without quotas. For each, give or link:

- Stable ID, exact restriction, affected choices, rationale, source and approval status.
- Applicable components, environments, data, jurisdictions and time period.
- Change authority, exception conditions, negotiability and review date or trigger where known.

Reference existing rules once. Distinguish external obligations from approved internal choices. Put assumptions and proposals in `unresolved-boundaries.adoc` with the question and who can clarify it, or flag unknown ownership.

## Conflicts

Verify scope and evidence on both sides. Distinguish a demonstrated conflict from a suspected one. Compare feasible options and their security, privacy, cost, complexity and consistency consequences. A shorter retention period, for example, still stores data.

Obtain a decision from the responsible authority before relaxing a restriction. Management cannot waive applicable law. Record approved resolutions and remaining limits; link architectural choices to ADRs and use the catalog workflow for requirement changes.

Recheck validity when sources or scope change. Check links and consistency with chapters 3, 4 and 9 using the [review checklist and conflict templates](references/checklists.md). The [worked examples](references/examples.md) illustrate structure only; their policies and numbers are fictional.
