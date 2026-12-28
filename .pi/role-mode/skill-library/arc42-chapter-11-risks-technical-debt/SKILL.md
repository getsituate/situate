---
name: arc42-chapter-11-risks-technical-debt
description: Assess and document architectural or operational risks, existing technical debt and mitigations in arc42 chapter 11. Do not classify missing future features as debt by default.
---

# Risks and technical debt

The CTO leads assessment. Involve the CEO perspective when a response affects scope, cost, commitments or timing. The user decides those trade-offs. Keep confidential incidents and exploitable production details out of public records.

Check relevant stakeholder concerns, external interfaces, quality scenarios, development and deployment processes, data flows and code evidence. Link affected requirements, interfaces, decisions, scenarios or implementation locations. State what remains unassessed.

## Choose the record by what is known

In `docs/architecture/11-risks-technical-debt/`, separate the following:

- **Risk** (`technical-risks.adoc`): Under what conditions could an event occur, what behavior would it affect, and what would the consequence be? Assess likelihood and impact separately. Explain priority, evidence and uncertainty. Qualitative judgments suffice. A risk priority number (likelihood × impact) can only order entries on a stated scale; it is not a probability or expected loss.
- **Debt** (`technical-debt.adoc`): What compromise already exists, why was it made, and which symptoms or costs does it cause now? Describe a proportionate resolution, dependencies and supported effort estimate, or identify what prevents estimation. Link any resulting future risk separately. An unassessed inventory does not mean there is no debt.

Record operating conditions and the review horizon. Use “unknown” when evidence cannot support a rating. Severe data-loss or security consequences may warrant action regardless of score. A score grants no approval or automatic acceptance.

## Make the response reviewable

Compare avoidance, mitigation, transfer and acceptance where applicable. Explain business impact, technical consequences and what operations can monitor. Do not invent probabilities, financial losses or deadlines, or recommend a rewrite merely to clear an entry.

Record the response status, owner or ownership question, verification needed and a useful review trigger or agreed date. Reassess after relevant incidents, dependency or requirement changes, mitigation trials or agreed milestones. Use calendar intervals only for an operational need with an owner. Keep accepted risks visible with monitoring and reassessment conditions. Close an item only with evidence or an explicit decision.
