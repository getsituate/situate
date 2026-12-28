---
name: arc42-chapter-04-solution-strategy
description: Summarize the system-wide solution strategy in arc42 chapter 4 and connect it to goals and constraints. Use chapter 9 for individual decision records.
---

# Solution strategy

The CTO leads technical direction within the CEO’s agreed product scope and business limits. Read chapters 1–3 and relevant decisions before recommending an approach.

Keep `docs/architecture/04-solution-strategy/` focused on choices that shape the system beyond a single change. Consider structure, integration, data ownership, delivery and quality only where they matter. For each approach, make the following traceable:

- Which goal, constraint or external interaction in chapters 1–3 drives it?
- What direction does it set, why does it fit, and what benefit, cost or limitation follows?
- Is it proposed, accepted or evidenced in the implementation? Link to the supporting decision and relevant views. Discussion alone does not establish acceptance.

Keep meaningful alternatives and unresolved questions visible. Link detailed trade-offs to chapter 9, including system-wide decisions, and mechanisms to chapters 5–8. Omit technology lists without rationale and choices made only to fill a template.

Recheck affected statements when goals, constraints or decisions change. For AsciiDoc links, use the chapter’s `{strategy-requirements-root}` and `{strategy-diagrams-root}` with topic fallbacks so paths resolve both individually and in the assembled document.
