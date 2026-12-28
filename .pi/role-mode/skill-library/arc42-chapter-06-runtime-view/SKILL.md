---
name: arc42-chapter-06-runtime-view
description: Trace an architectural runtime scenario, lifecycle transition or recovery sequence across participants in arc42 chapter 6. Use chapter 7 for where they run.
---

# Runtime view

The CTO selects consequential flows, not routine framework calls. Read the corresponding requirements, chapter 5 components and relevant implementation first. Consider critical use cases, external exchanges, startup, shutdown and recovery. Include at least one error or exception scenario in the chapter.

In `docs/architecture/06-runtime-view/`, give each scenario a descriptive heading and consistent AsciiDoc numbering. State its scope, trigger and preconditions. Map internal participants to chapter 5 and external actors and systems to chapter 3.

Use a sequence diagram or concise ordered description. Show who exchanges what, who owns state changes and which ordering or concurrency affects the outcome. Split complex flows at meaningful boundaries. Keep diagram sources and SVGs together using the [diagram workflow](../../../../docs/architecture/README.md#update-diagrams).

For each important branch, identify what the user or caller can observe and what state remains. Check partial completion, retries, duplicates, interruption and unavailable dependencies where relevant. If confirmation is lost, distinguish an unknown outcome from proof that nothing happened.

Separate proposed flows from verified behavior. Do not infer replay, rollback, retry or consistency guarantees. Link consequential choices to ADRs and quality scenarios.

## Further Reading

- arc42 Documentation: https://docs.arc42.org/section-6/
- PlantUML Sequence Diagrams: https://plantuml.com/sequence-diagram
- arc42 Tips by Keyword: https://docs.arc42.org/keywords/
