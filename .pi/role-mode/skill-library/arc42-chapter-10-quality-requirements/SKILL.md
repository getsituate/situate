---
name: arc42-chapter-10-quality-requirements
description: Specify measurable quality scenarios, priorities or an ATAM quality tree in arc42 chapter 10. Use chapter 1 for the short list of architectural quality goals.
---

# Quality requirements

Read chapter 1 and the relevant catalog entries. The CEO establishes stakeholder value and business priority; the CTO assesses feasibility, trade-offs and verification. Link approved requirement IDs rather than maintaining separate targets. Use the catalog workflow before changing approved needs.

In `docs/architecture/10-quality-requirements/`, connect each significant quality outcome to its business goal and agreed priority. Keep other approved requirements linked even when they do not drive the architecture. For a quality tree, consider all ISO/IEC 25010 characteristics, omit irrelevant branches and attach scenarios as leaves. Keep missing relevant scenarios visible. Use high, medium or low only where priorities are known.

## Can a reviewer tell whether the outcome occurred?

Describe each scenario through **source**, **stimulus**, **environment**, **affected artifact**, **expected response** and **observable measure**. Identify the actor or initiating system separately from the event. Specify units, load, duration and failure conditions where they affect the result.

For example, “recover after interruption” leaves open when work stops, which state must survive and what to inspect on reopen. Ask for missing conditions or thresholds. Mark proposed measurements as unresolved until agreed; do not invent service levels, capacity or coverage targets.

Distinguish the required outcome from an implementation tactic and from test evidence. Check the verification policy in `quality-overview.adoc` and keep open evidence questions in `quality-scenarios.adoc`. Link trade-offs to chapter 9 and unresolved risks to chapter 11.

## References

- Use the [quality characteristic checklist](references/iso25010-checklist.md) to discover relevant concerns, not to claim standards compliance.
- Read [scenario examples](references/scenario-examples.md) when defining stimulus, response, and measurement.
- Consult the [ATAM guide](references/atam-guide.md) for scenario-based trade-off reviews.
