---
name: arc42-chapter-01-introduction-goals
description: Write or review the arc42 chapter 1 overview of Situate’s purpose, stakeholder expectations and architectural quality goals. Use chapter 10 for detailed measurements.
---

# Introduction and goals

The CEO leads purpose, priorities and stakeholder expectations. The CTO checks feasibility and architectural implications. Neither role substitutes for user approval.

Read the product documentation and relevant catalog entries. Keep the three AsciiDoc topics in `docs/architecture/01-introduction-goals/` aligned:

- **Requirements overview:** Explain whose problem Situate solves, the intended business and user outcomes, essential capabilities and scope limits. Keep it under a page unless complexity warrants more. Link goal and requirement IDs instead of duplicating the catalog.
- **Quality goals:** Prioritize only outcomes that shape architectural choices. For each, explain who benefits, give a concrete situation and observable acceptance criterion, and link to the corresponding chapter 10 scenario or quality tree. Check feasibility and stakeholder validation. Flag missing thresholds, priorities or validation rather than inventing them. A design tactic is not a user need.
- **Stakeholders:** Use a table of relevant business and technical roles, their specific expectations and useful public role references. Distinguish documented decision authority from influence. Use a 2×2 interest and influence matrix to identify whom to consult; keep private assessments and contacts out of public files. Recheck expectations when roles or priorities change.

Use the following examples for structure only, not as evidence or approved targets.

## References

- Read [quality scenario examples](references/quality-scenarios-examples.md) when drafting measurable goals.
- Use [stakeholder templates](references/stakeholder-templates.md) for discovery; exclude private contacts from public documentation.
- Consult the [Q42 quick reference](references/q42-quick-reference.md) when categorizing quality concerns.
