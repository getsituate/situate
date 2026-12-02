---
name: verifying-user-guides
description: Check end-user documentation against the relevant product release, platform, and interface language. Use before writing or changing product claims, or when reviewing procedures, limitations, screenshots, and recovery guidance.
---

# Verify user guides

## Establish the evidence

Identify the app version or checkout, platform, interface language, and relevant starting state. Prefer a walkthrough on the intended release or build for claims about what people see and do. If that is unavailable, inspect the relevant implementation, behavior tests, and localization catalogs. Code and tests can support specific claims but do not prove the whole workflow was observed. A requirement describes intent, and a mockup describes a design; neither establishes shipped behavior.

Check the claims that affect a reader's next decision: prerequisites, permissions, labels, platform differences, defaults, limits, prompts, observable outcomes, and available recovery. Verify sensitive claims about data loss, reversibility, privacy, cost, or external effects separately. Do not infer success or an unchanged state from a failed or interrupted attempt.

## Walk the draft

Use an isolated workspace and synthetic material. Start where the article tells the reader to start, follow the written steps without filling in gaps, and check the final state. Inspect common failure paths when the guide describes them. Follow repository rules for native runs and do not exercise irreversible or external actions on real data or accounts.

Check that screenshots match the described state and language, links lead to the intended section, and the rendered guide preserves headings, lists, and warnings. For localized versions, compare labels to that locale's UI and ensure conditions and consequences survive translation.

Review the article separately for reader comprehension: can someone find the right section, identify the next action, and recognize success? For a high-impact guide, recommend a test with someone from the intended audience. Give them the task goal without suggesting a path and observe where they need help. A product walkthrough checks technical accuracy; it is not a reader test.

Report observed behavior, source-supported claims, and unverified points separately when they differ. Omit or defer claims that lack evidence; if the missing detail is necessary for the guide, say what needs confirmation. Keep review and verification notes out of the article.

## Reference

[GOV.UK: using moderated usability testing](https://www.gov.uk/service-manual/user-research/using-moderated-usability-testing)
