---
name: verifying-user-guides
description: Verify Situate end-user guide claims before drafting or changing them, or review steps, screenshots and recovery against a specific build and locale.
---

# Verify user guides

## Establish the evidence

Identify the app version or checkout, platform, interface language, and relevant starting state. For a released guide, check that the evidence applies to that release. A newer checkout alone cannot confirm an older label or capability. Prefer a walkthrough on the intended release or build for claims about what people see and do. If that is unavailable, inspect the relevant implementation, behavior tests, and localization catalogs. Code and tests can support specific claims but do not prove the whole workflow was observed. A requirement describes intent, and a mockup describes a design; neither establishes shipped behavior.

Check the claims that affect a reader's next decision: prerequisites, permissions, labels, platform differences, defaults, limits, prompts, observable outcomes, and available recovery. Distinguish controls and behavior provided by Situate from those supplied by a generated plugin or an external provider. Verify sensitive claims about data loss, reversibility, privacy, cost, or external effects separately. Do not infer success or an unchanged state from a failed or interrupted attempt.

For a feature reference, check when each described control appears, what it opens or changes, and whether a further action is needed to apply the change. When suggesting chat as a way to review a result, check which information the conversation has and which details the reader needs to supply.

## Check model-dependent claims

If the guide depends on how Situate interprets a request, try the example with a real model in an authorized run using synthetic material. Start with the short request a reader would send, without supplying answers the reader wouldn’t know yet. Check whether it starts work, asks a question, or offers advice. If the guide teaches a revision, try the follow-up and verify the resulting change. Report what you observed for that model, build, and setup; a successful run does not establish that every provider or request will behave the same way. A scripted reply or seeded workspace can illustrate the interface, but cannot verify how a real model interprets a prompt or whether an untested external action succeeds.

## Walk the draft

Use an isolated workspace and synthetic material. Check that later steps use only information the example supplies or Situate can obtain. Start where the article tells the reader to start, follow the written steps without filling in gaps, and check the reader’s actual goal. Finding a familiar message tests access, not whether a list of unanswered messages is correct. Inspect common failure paths when the guide describes them. Follow repository rules for native runs and do not exercise irreversible or external actions on real data or accounts.

Check that screenshots match the described state and language, links lead to the intended section, and the rendered guide preserves headings, lists, and warnings. For localized versions, compare labels to that locale's UI and ensure conditions and consequences survive translation.

Review the article separately for reader comprehension: can someone find the right section, identify the next action, and recognize success? For a high-impact guide, recommend a test with someone from the intended audience. Give them the task goal without suggesting a path and observe where they need help. A product walkthrough checks technical accuracy; it is not a reader test.

Report observed behavior, source-supported claims, and unverified points separately when they differ. If the app contradicts the guide, report the discrepancy rather than changing the app. Omit or defer claims that lack evidence; if the missing detail is necessary for the guide, say what needs confirmation. Keep review and verification notes out of the article.

## Reference

[GOV.UK: using moderated usability testing](https://www.gov.uk/service-manual/user-research/using-moderated-usability-testing)
