# Situate — Positioning and messaging

## Positioning

**Situate is an AI-powered organizer that adapts to the way you work.**

For example, you might keep tasks in project notes and want to see what’s still open across projects. Describe the view you need and ask Situate to build it with you. The tasks stay in the notes where you wrote them.

Lead with the ability to keep a working method you like. Explain what you ask Situate to change and what work that saves. Whether this is the strongest reason to try Situate is a [market hypothesis](marketing/positioning-rationale.md).

Three areas form the product core:

- **Knowledge and document management:** capture, organize, connect, maintain, and reuse personal context and documents.
- **Task management:** organize and follow up on tasks and commitments.
- **Extensibility:** create suitable plugins from user requests.

None of these areas is subordinate to another. The product should support the user's organizational methods rather than require a fixed system. See the [product direction and business model](product-concept.md).

## Audience and benefit

Start with people who have developed a way of organizing their lives and keep running into limits in their tools. They may maintain a second task list by hand or repeatedly gather the same information before replying to an email. They can describe the problem in everyday language. They do not need to be developers.

The primary promise is less manual coordination and support that fits the user's way of working. Extensibility explains how the product can address individual needs; it is not a promise that every requested integration can be implemented safely or reliably.

## Message hierarchy

1. **Fit:** Keep your working method. Describe a view, tool or workflow you need and use AI to build it with Situate.
2. **Benefit:** Show the routine work this saves, such as copying tasks into a separate list or gathering details for a reply.
3. **Context:** Show which notes, tasks and documents the example uses. Identify any connections needed for email, calendar or other sources.
4. **Trust:** Explain where files live, what the chosen AI provider receives and what people can inspect in the open-source code.

One possible introduction:

> Keep your notes. Build the tools you’re missing.
>
> Situate is a free, open-source desktop app for your notes and tasks. Describe the tool you need and ask Situate to build it with AI.

For a guide, lead with the task the reader wants to complete. For example, “Turn an email into a task” is more useful in a search result than a general introduction to Situate.

Situate serves one person. It is not a shared workspace; collaboration remains in external services that can be connected through integrations.

## User direction and responsibility

Users choose the sources to connect, tools to create, and work to perform. The assistant should not independently expand its goals or capabilities. Deliberately configured recurring workflows are compatible with user direction; their authorization scope still needs to be clear.

Actions execute within user requests and configured access without per-action approval. Internal organization remains reversible; users can inspect outcomes and stop ongoing work. Describe that as a product requirement until its enforcement is implemented and verified.

Users need understandable information about plugin access, generated-code risks, and AI errors. Their responsibility for choosing tools does not replace the provider's responsibility for its software.

## Trust claims and limits

- The local app is free. AI features require configured access to a supported provider, which may charge for use. People can still read and edit local notes if their AI provider is unavailable. Explain this when answering questions about access to files. Do not market Situate as an organizer for working without AI. Paid synchronization and managed AI are [planned services](product-concept.md#free-application-and-optional-services).
- Public source code enables inspection; it does not prove that an independent security audit has occurred.
- Original software and documentation use MIT; original artwork uses CC BY 4.0. Describe the [license scope and third-party exceptions](../LICENSING.md) accurately; free reuse does not imply official affiliation.
- Encrypted synchronization does not establish end-to-end encryption or private AI processing. Describe each data flow separately.
- Plugin access and security boundaries remain to be designed and verified. Do not present user-selected sources or product principles as proof of technical isolation.
- Do not promise unlimited AI usage, error-free actions, universal integrations, or automatic resolution of every synchronization conflict.
- Distinguish supported platforms and available features from roadmap targets. Do not imply that a downloadable release exists in this repository.

## Differentiation

Choose the example that best explains the work saved. A conversation can be enough when someone has already made the decisions and needs to bring the answers together. A party host can ask for a reply using the meal counts in their notes and the schedule in a PDF.

A [custom view](../client/app/src/user-guide/content/articles/build-your-first-plugin.adoc) makes sense when the work recurs and the person has a particular way of doing it. For example, someone who reviews projects every Friday might want overdue tasks grouped by client, with a link back to each project note. The tasks change each week; the review follows the same rules. Avoid claims that only Situate can do this.

## Avoid

- “Full control” or “complete security” without precise, verified boundaries.
- “Adapts to you” without explaining whether adaptation follows a user request or occurs automatically.
- “Your data is private” without identifying who can access it during synchronization and AI processing.
- A call to download an Early Alpha or use a platform that is not actually available through the linked destination.
- Messaging that turns a preferred organizational method or technical expertise into a prerequisite.
