---
name: writing-user-guides
description: Plan, draft or revise Situate end-user tutorials, task guides, feature references, explanations and troubleshooting articles, not developer setup or API docs.
---

# Write user guides

## Choose the article's job

Follow the [guide authoring and preview workflow](../../../../docs/user-manual/README.md). Extend an existing article when it serves the same need. Keep section IDs stable across edits and locales. Use `verifying-user-guides` before drafting or changing product claims.

Identify the reader, what they already know, and what brought them to the page. Use their goal in the title, not the feature or menu name, when the page helps them act. Make the article useful to someone who lands on it directly.

- **Tutorial:** guide a new reader through a small, safe example with visible progress.
- **How-to:** get the reader from a known starting point to a concrete result.
- **Troubleshooting:** start from a recognizable symptom. Order checks so the reader can choose the next action safely. Explain when to stop or seek help if there is a known escalation path.
- **Reference:** make exact options, defaults, and limits easy to look up.
- **Explanation:** show how something works or why a choice matters. Put background on its own page when it would interrupt a task; keep any context needed for the current decision next to that decision.

Choose a primary purpose. Link to related material at the point it is useful; do not turn these forms into a mandatory site structure.

## Separate feature references from task guides

Write a feature reference for someone who has opened a view or is looking for a control. Explain what the view is for and where to find it. Group related controls and states under headings readers can scan. Use the labels they see, and say when a control is available, what happens when they use it, and what they should expect next. Distinguish opening a menu or confirmation from applying the change. Explain defaults, limits, and consequences where they help someone decide. A short example can clarify a rule without asking the reader to follow a whole scenario.

Write a task guide for someone who wants a result. Show the starting state, the actions needed, and how to recognize the result. Include the details needed to finish the task without requiring a detour to the reference. Link from the relevant step to the explanation of a control or choice, and from the reference to the task where someone can try it. For example, explain how _Devices_ affects scheduled runs in the Activity reference and link to it from the step that assigns a device for a morning briefing.

## Teach AI-assisted work through examples

Start with an everyday task and show what the reader can hand off. Carry an example across articles when the next task makes the benefit clearer: save an idea in a project note, then use that note to plan the next step in a later chat. Tell readers who arrive at the later article what they need to follow it without reading the whole series.

Start first-time setup examples without the connection or tool the reader came to create. Leave routine research to Situate. Ask readers only for decisions, access or information Situate cannot obtain.

Write example requests in everyday language. Name the material to use and say what should change or stay as it is when that distinction matters. If it matters whether Situate discusses an idea, acts once, or builds something reusable, make that intent explicit in the request. When introducing a working method, contrast a one-time request with a preference saved for future work. Saving a preference does not start work on its own or reorganize existing material.

When readers build or adapt a tool, carry one small example from the first request through a revision. Show where to inspect the result, give one follow-up that says what to change and what to keep, and check the part that changed. Offer other extensions as brief ideas if they help readers choose what to try next. A guide to finding a setting or finishing a fixed procedure does not need a revision step.

Distinguish a suggestion in chat from a saved change. Show where readers can see what actually changed; do not use the assistant's reply alone as confirmation. When the result depends on the provider, permissions, or what Situate built, describe the example as one possible path. Explain the difference where it changes the reader’s next action. For example, an enabled connection may still need the reader to sign in.

## Make the path usable

Put relevant requirements, such as access, a supported platform, or a starting state, before the steps that depend on them. Give the location before the action if the reader could otherwise start in the wrong place. Number steps when order matters. Use one main action per step and distinguish optional actions or alternatives from the main path.

Tell the reader what they can observe at points where it helps them continue, and how to recognize success. Put significant consequences before the action, especially for irreversible changes, costs, or sharing data. Keep recovery guidance near the point of failure; prefer an available next action to a list of possible causes.

Show the main path first. When people need different steps depending on where they are, give each path a descriptive heading, such as “During workspace setup” or “In an existing workspace.” In troubleshooting, group fixes by recognizable symptom and start each group with the next action. Give separate conditions or decisions their own short paragraphs instead of packing them into one bullet.

## Help readers make choices

When options depend on what readers already have or need, organize the choices around those starting points. For AI access, help someone with an existing account or API key find their route, and explain what someone without either needs to get started. Define a technical term where it first affects the choice. Keep costs and data sharing in the flow before the relevant action; link to background such as local storage, offline use, or server configuration when it is not needed for the next step.

When a step offers a choice, check what the product recommends and why. Look at visible guidance, maintained product documentation, or the behavior and tests for the target release. If there is a supported preference, tell readers what to choose, when the advice applies, and the practical reason. For example, when a model picker offers Recommended, check which connections it supports and explain that Situate maintains the recommendations. Do not promise that every account can use the model or that it is always the best choice.

Use AsciiDoc `TIP:` for an optional recommendation or shortcut, and `NOTE:` for context that changes how the reader interprets a step or result. Put each next to the relevant decision. Keep essential prerequisites, required actions, and consequential warnings in the main flow before the action they affect. Skip callouts that repeat the surrounding text or have no concrete benefit.

When chat can help review a result, tell readers which conversation to use or what information to bring to a new one. Distinguish asking Situate to explain a result from asking it to repeat the action. Keep checks for unconfirmed changes in the service where they may have happened.

## Write for someone using the product

Address the reader in the form used by the product. Use direct verbs and familiar words. Match control labels in the relevant interface language, use one term per concept, and explain specialist terms only where readers need them. Distinguish what the reader does from what the app does. Avoid internal names, promotional claims, and words such as “just” or “obviously.”

Use descriptive headings and link text. Avoid directions that depend only on color, shape, or position. Reserve bold text for exact labels of interface controls the reader needs to find or use in an instruction. Leave provider names, general emphasis, and contextual labels in normal text. Use real headings for sections, not bold text followed by a colon.

## Show text readers can enter

Use a titled AsciiDoc literal block with the `.guide-input` role for an example message or an answer to a form. Give the block a short title that names what the reader will enter. Preserve the exact text and line breaks. Use source blocks for examples where syntax matters and quote blocks for attributed material.

## Decide what to illustrate

Choose images that answer a reader’s question. In a reference, show where to find a control or how to distinguish similar states. In a task guide, show what the reader can compare with their own result, along with any control that’s hard to find on the way. Skip images that only repeat a clear instruction. Reuse an existing image if it still matches the relevant state, version, and language; otherwise use `capturing-user-guide-screenshots` during the task unless the request is text only or review only.

Place the image beside the step or explanation it supports. Provide meaningful alternative text and keep essential instructions in text.

## Review the draft

At each choice, check whether readers can tell which option fits without reading ahead. Move any decisive condition before the choice. After the action, show how to recognize success.

Read the draft for repeated explanations and stiff phrasing. Use `humanizer` if available and the prose still sounds formulaic. Preserve exact interface labels, conditions, and consequences. In an introductory AI tutorial, check whether readers could apply the same approach to their own material and recognize the outcome without copying the example word for word.

Run the documented catalog, page and link checks. Open the rebuilt guide in its preview. At a wide and a narrow width, check whether you can find the relevant path and its first action from the headings and paragraph openings. If a reader has to read an entire block just to find their situation, separate the paths or move secondary detail closer to where it is needed. Fix unnecessary bolding in the source rather than relying on styling to hide it. If the preview cannot run, report that limitation.

## References

[Diátaxis: documentation types](https://diataxis.fr/start-here/) · [Google: procedures](https://developers.google.com/style/procedures) · [GOV.UK: bold text](https://guidance.publishing.service.gov.uk/formatting-content/text-formatting/bold/) · [W3C: writing for web accessibility](https://www.w3.org/WAI/tips/writing/)
