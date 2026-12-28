---
name: arc42-chapter-09-architecture-decisions
description: Integrate ADRs into arc42 chapter 9, check decision status and supersession links, and reconcile affected views. Pair with writing-adrs for the record itself.
---

# Architecture decisions

The CTO maintains one decision collection. Load [writing-adrs](../writing-adrs/SKILL.md) for record format, rationale and lifecycle. Use ADRs for consequential choices, not routine implementation details. Chapter 4 summarizes strategic direction; chapter 9 preserves why choices were made, including system-wide ones.

## Check the decision trail

- Use `docs/architecture/09-architecture-decisions/ADR-NNNN-title.adoc`. Include each record in `docs/architecture/09-architecture-decisions.adoc` and check its title, status and links in the assembled document. Do not create placeholders or parallel role-specific records.
- Link the problem and drivers to relevant requirements, constraints and affected views. Record real alternatives, reasons for rejecting them, the choice, rationale, benefits and negative consequences. Do not invent options or approval.
- Verify status against the authorized decision. Acceptance does not establish implementation or successful verification. Refer scope, spending or product commitments to the user; an ADR grants no business approval.
- For a replacement, preserve the original reasoning, update the old status and link both records to each other. Check that readers can find the current decision from the index and historical record. Update affected architectural views where authorized.

Use example content only as a structural aid. Situate’s AsciiDoc and lifecycle conventions take precedence.

## Resources

- Read [ADR examples](references/adr-examples.md) for hypothetical decision narratives.
- Use the [templates collection](references/templates.md) to choose appropriate detail.
- Adapt the [ADR content template](assets/adr-template.md) to AsciiDoc; do not create a second decision collection.

## References

- Michael Nygard's original ADR blog post (2011)
- MADR (Markdown ADR) project: adr.github.io/madr
- arc42 Template: arc42.org
- AWS Architecture Blog: ADR Best Practices
