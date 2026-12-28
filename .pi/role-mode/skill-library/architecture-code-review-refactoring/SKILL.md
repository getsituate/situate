---
name: architecture-code-review-refactoring
description: Review or refactor ownership, dependency direction and testability across modules. Use for structural changes, not local naming or formatting.
---

# Architectural review and refactoring

Read the changed behavior, relevant requirements, current decisions, and neighboring implementation. Identify the smallest meaningful boundary affected by the request. Review-only work does not authorize edits.

Trace control and data across that boundary. Ask who owns each invariant, who may modify the data, what contract callers rely on, and whether errors or partial results leak across layers unexpectedly. Look for cycles, hidden cross-module storage access, transport details in business rules, and shared abstractions with unrelated responsibilities.

Evaluate findings against actual change pressure and behavior. Do not mandate interfaces, DTOs, ports, services, or additional layers without a concrete benefit. For example, if two callers can write the same record, check whether both enforce its revision rule. Moving a check into one view leaves the other writer unprotected.

Report consequential findings with file locations, a failure or maintenance scenario, and a focused remedy. Identify the caller and invariant at risk. Separate demonstrated defects from uncertain risks and preferences. If no consequential defect emerges, say so and note any unverified paths.

When authorized to refactor, preserve externally observable behavior and unrelated work. Make the smallest structural move, test the affected contract, and check failure paths as well as successful use. Update architecture documents only when their documented boundaries or behavior change.
