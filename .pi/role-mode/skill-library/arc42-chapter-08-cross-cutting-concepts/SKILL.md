---
name: arc42-chapter-08-cross-cutting-concepts
description: Explain how a shared rule or mechanism applies across building blocks in arc42 chapter 8. Keep a single component’s internals in chapter 5.
---

# Cross-cutting concepts

The CTO documents a concept when multiple blocks rely on the same rule and would otherwise repeat it. Check the actual design for shared domain models, security, persistence, synchronization, error handling or diagnostics. Include only relevant concepts.

Give each topic in `docs/architecture/08-cross-cutting-concepts/` a name readers can find by problem or mechanism. Explain:

- What problem does the rule address, which blocks follow it and what must each do?
- How does the mechanism enforce the rule? Where does it stop applying, and what happens on failure?
- Which code locations or short representative examples show existing behavior? Label proposed mechanisms and unresolved choices explicitly.

Link the concept and affected chapter 5 blocks in both directions. Check chapter 6 flows for consistent ownership and exceptions. Link rationale to chapter 9 and expected outcomes to chapter 10. Use chapter 6 for the sequence of one interaction rather than the shared rule. Keep framework tutorials and repeated component descriptions out of the concept.

## References

Read [concept examples](references/examples.md) for representative structures, the [concepts vs. building blocks guide](references/concepts-vs-building-blocks.md) when placement is unclear, and the [review checklist](references/checklist.md) before finalizing a concept.

For arc42 guidance, see:

- [arc42 Concepts Documentation](https://docs.arc42.org/section-8/)
- [Tip 8-1: Explain the Concepts](https://docs.arc42.org/tips/8-1/)
- [Tip 5-10: Use crosscutting concepts for similarities](https://docs.arc42.org/tips/5-10/)
- [Tip 8-11: Hyperlink between Building Blocks and Concepts](https://docs.arc42.org/tips/8-11/)
