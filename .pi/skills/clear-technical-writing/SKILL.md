---
name: clear-technical-writing
description: Write, simplify or audit developer documentation, architecture explanations, technical tutorials and API references for missing context and changes in meaning.
metadata:
  version: "1.0.0"
---

# Clear technical writing

Unless the brief says otherwise, assume a technically experienced reader new to the project. Preserve the document's language unless asked to translate. Ask for the text, file or topic if missing. Ask about the audience only if the answer would materially change the result.

Read [editing examples](references/examples.md) on first use or when the right edit is unclear.

## Protect the facts

Read the whole affected passage and enough context to resolve its terms and references. Consult relevant definitions, code or authoritative sources only as needed and authorized. For new text, establish the factual basis first. Distinguish requirements and proposals from current behavior.

Keep a private working record of what must survive the edit:

- Actors, ownership, causes, order and lifecycle boundaries.
- Preconditions, exceptions, negation, quantifiers, defaults, units and limits.
- Guarantees, uncertainty, attribution and the force of `must`, `should` and `may`.
- Public identifiers, technical terms, commands, code, URLs, citations, stable IDs, anchors and required notices.

Preserve commands and code unless changes were requested or a verified correction is in scope. Never change an interface or product behavior to simplify the explanation.

## Find what the reader is missing

Distinguish awkward wording from a missing explanation. If “the projection is rebuilt” leaves readers wondering what the projection contains or who rebuilds it, shortening the sentence won't help. Supply the missing fact from an authorized source or report the gap separately. Never guess an actor, API, default, rationale or guarantee. Keep passive voice when the actor is unknown or unimportant.

Use the section's purpose to decide what belongs, without reorganizing the site:

- **Explanation:** Show what problem the mechanism solves, how its parts interact and where its limits or trade-offs matter. Name the trigger, caller or data owner when relevant. Use a small verified example with synthetic values if helpful. State the limits of any analogy that might mislead.
- **Tutorial:** Give safe prerequisites and observable milestones so a learner can tell whether to continue.
- **How-to:** Put conditions before the actions they govern. Number ordered steps and include supported outcomes and relevant failure cases.
- **Reference:** Make exact values, units, defaults, constraints and exceptions easy to find. Leave a precise entry alone rather than turning it into a lesson.

Define or link unfamiliar terms at first use. Keep precise terms consistent. Prefer familiar verbs and concrete subjects; resolve ambiguous pronouns. Split overloaded sentences without separating conditions from consequences. Use bullets for parallel items and tables for comparisons. Link optional depth rather than dropping qualifications.

Preserve passages that work. Keep natural connections between ideas rather than forcing each clause into a short sentence. Avoid filler, forced enthusiasm, slang, rhetorical questions and assurances that a task is easy. A useful definition can make the text longer. Do not optimize for a word blacklist, sentence length, reading grade or percentage reduction.

## Check fidelity and comprehension separately

**Fidelity:** Compare the revision with the source and protected facts. Trace new claims to evidence. Could someone now act in a case the original excluded? Did an attempt become a guarantee, or a recommendation become mandatory? Check identifiers, links, anchors, commands and code. Correct discrepancies and flag unresolved gaps outside the document.

**Comprehension:** Can a newcomer explain the relationship, identify the next action and its expected result, or find the applicable constraint without unstated project knowledge? Self-review and readability scores cannot establish reader understanding. Do not automatically invoke another writing skill. If a humanizer pass is requested, repeat both checks afterward.

## Deliver only the requested work

- **Review only:** Do not edit files. Order findings by impact and cite the passage, reader difficulty and suggested correction.
- **Pasted text:** Return the revision without a preamble. Add a separate note only for unresolved gaps or consequential ambiguity.
- **File edit:** Preserve unrelated work. Report changed files, checks and blockers briefly.
- **New documentation:** Give readers the verified document without research notes, editing commentary or quality claims.

For methodology questions, read [research.md](references/research.md). When assessing the skill itself, use [evaluation.md](references/evaluation.md).
