---
name: arc42-chapter-05-building-block-view
description: Write or review arc42 chapter 5’s static building block hierarchy, black boxes, white boxes, ownership and dependencies. Use chapter 6 for interaction order.
---

# Building block view

The CTO owns the structural view. Start at the chapter 3 boundary. Distinguish proposed blocks from implemented ones; check implemented responsibilities and dependencies against code.

## Organize by level

Level 1 is mandatory. Show the whole system as a white box with every immediate child described as a black box. Its external interfaces must match chapter 3.

In `docs/architecture/05-building-block-view/`, organize sections, topic files and chapter includes by level, not depth first. Finish all Level 2 refinements before Level 3. At each deeper level:

- Group refinements by parent. Name and link each refined block to its black-box description in the immediately preceding level.
- Describe only its immediate children beneath that white box. Keep siblings at the same heading depth. Put their internal refinements in the next level’s section.
- Refine only where complexity, risk or reader need justifies it. Do not invent components, empty levels or a class inventory.

## Check each boundary

For each **white box**, show one abstraction level in a readable diagram with the parent, children and dependencies. Explain why responsibilities are grouped this way and how important dependency directions are enforced.

For every **black box** shown, give a concise responsibility, exposed interfaces and relevant inputs, outputs, quality constraints, owned data and dependencies. Link implemented blocks to real code locations. Keep internals out of the black-box description.

Trace every refinement back to Level 1 without skips. Compare names and ownership with runtime and deployment views. Preserve stable anchors and repair affected links on authorized moves. Check the assembled include order and rendered diagrams against the [architecture guide](../../../../docs/architecture/README.md).
