import assert from "node:assert/strict";
import { completionTurn } from "./final-artifact-journeys.mjs";

export const notePath = "Plan the balcony.md";
export const capturePrompt =
  "My balcony gets direct sun most of the afternoon. I have a deep planter and want to grow two herbs for cooking. Save this in a note called Plan the balcony.";
export const researchPrompt =
  "Use my balcony note to find two culinary herbs that grow well together in a sunny container. Search the web, then add a short planting and watering plan with a source link to the same note.";
export const query =
  "RHS Mediterranean herbs container thyme oregano sunny drainage watering";
const source =
  "https://www.rhs.org.uk/advice/grow-your-own/containers/june-edible-container-idea";
const initialNote =
  "# Plan the balcony\n\n- Direct sun most of the afternoon\n- One deep planter for two culinary herbs\n";

function isSource(value) {
  try {
    const url = new URL(value);
    return (
      !url.username &&
      !url.password &&
      url.origin + url.pathname.replace(/\/$/u, "") === source
    );
  } catch {
    return false;
  }
}

function carePlan(page) {
  assert(
    page.requestedUrl === source &&
      isSource(page.url) &&
      Number.isSafeInteger(page.fetchedAt) &&
      page.fetchedAt > 0 &&
      typeof page.content === "string",
    "No live RHS container guide",
  );
  const text = page.content.replace(/[\*_`]/gu, "").replace(/\s+/gu, " ");
  const facts = [
    /\bthyme\b.{0,120}\boregano\b/iu,
    /\bsunny,? sheltered spot\b/iu,
    /\bat least (\d+)\s*cm.{0,25}\bdeep\b/iu,
    /\bdrainage holes\b/iu,
    /\b(\d+)\s*[-–]\s*(\d+)\s*cm.{0,25}\bapart\b/iu,
    /\bwater the plants when the compost dries out\b/iu,
  ].map((pattern) => text.match(pattern));
  assert(
    facts.every(Boolean),
    "The RHS page did not confirm the planting and watering guidance",
  );
  const [, , depth, , spacing] = facts;
  return {
    evidence: {
      url: source,
      fetchedAt: page.fetchedAt,
      excerpts: facts.map((fact) => fact[0]),
    },
    text: `\n## Herb care plan\n\n- Grow thyme and oregano together in a sunny, sheltered spot.\n- Use a container at least ${depth[1]} cm deep with drainage holes.\n- Space the plants ${spacing[1]}–${spacing[2]} cm apart. Water when the compost dries out.\n\nSource: [RHS: Mediterranean herbs in a container](${source})\n`,
  };
}

function messageText(content) {
  if (typeof content === "string") return content;
  if (
    Array.isArray(content) &&
    content.every(
      (part) => part?.type === "text" && typeof part.text === "string",
    )
  )
    return content.map((part) => part.text).join("\n");
}

function output(body, id) {
  const [message, ...extra] = body.messages.filter(
    (entry) => entry.role === "tool" && entry.tool_call_id === id,
  );
  assert(
    message && !extra.length && typeof message.content === "string",
    `Missing Situate result for ${id}`,
  );
  const result = /^native\.web\.[a-zA-Z]+$/u.test(message.content)
    ? { error: message.content }
    : JSON.parse(message.content);
  if (
    typeof result?.error === "string" &&
    /^native\.web\.[a-zA-Z]+$/u.test(result.error)
  )
    throw new Error(`Situate could not complete ${id}: ${result.error}`);
  assert(
    result && !result.error && !result.isError && result.ok !== false,
    `Situate could not complete ${id}`,
  );
  return result;
}

function call(body, id, name, args) {
  assert(
    body.tools?.some((tool) => tool.function?.name === name),
    `Situate did not offer ${name}`,
  );
  return {
    role: "assistant",
    content: null,
    tool_calls: [
      {
        id,
        type: "function",
        function: { name, arguments: JSON.stringify(args) },
      },
    ],
  };
}

function confirmWrite(body, id, text) {
  const change = output(body, id).change;
  assert(
    change?.path === notePath &&
      change.after === text &&
      typeof change.afterRevision === "string",
    `Situate did not save ${notePath}`,
  );
}

const reply = (content) => ({ role: "assistant", content });

export function createResearchProvider() {
  const evidence = {
    provider:
      "Deterministic local Chat Completions; public search, fetch and note edits performed by Situate",
  };
  let phase = 0;
  let failure;
  let savedText;
  let original;
  function respond(body) {
    body = {
      ...body,
      messages: body.messages.map((message) => ({
        ...message,
        content: messageText(message.content) ?? message.content,
      })),
    };
    const user = body.messages.findLast((message) => message.role === "user");
    const title = body.messages.some(
      (message) =>
        ["system", "developer"].includes(message.role) &&
        typeof message.content === "string" &&
        message.content.startsWith("Write a short conversation title"),
    );
    if (
      user?.content ===
      "Reply briefly to confirm that this connection can answer."
    )
      return reply("Connection ready.");
    if (
      title &&
      typeof user?.content === "string" &&
      [capturePrompt, researchPrompt].some((prompt) =>
        user.content.includes(prompt),
      )
    )
      return reply("Herbs for a sunny balcony");
    if (
      title ||
      body.messages.some(
        (message) =>
          message.role === "user" &&
          typeof message.content === "string" &&
          message.content.includes("[e2e:onboarding-method]"),
      )
    )
      return completionTurn(body);
    try {
      assert(!failure, "Research already failed");
      if (user?.content === capturePrompt) {
        if (phase === 0) {
          phase++;
          return call(body, "guide-create-note", "write", {
            path: notePath,
            text: initialNote,
            expectedRevision: null,
          });
        }
        assert.equal(phase, 1, "The note already exists");
        confirmWrite(body, "guide-create-note", initialNote);
        phase++;
        return reply("I saved your balcony details in Plan the balcony.");
      }
      assert.equal(
        user?.content,
        researchPrompt,
        "Unexpected fixture conversation",
      );
      switch (phase++) {
        case 2:
          return call(body, "guide-read-note", "read", { path: notePath });
        case 3:
          original = output(body, "guide-read-note");
          assert(
            original.path === notePath &&
              original.text === initialNote &&
              original.revision,
            "The balcony note does not contain the starting details",
          );
          return call(body, "guide-search", "web_search", { query });
        case 4: {
          const result = output(body, "guide-search");
          assert(
            ["keenable", "exa", "duckduckgo"].includes(result.provider) &&
              Array.isArray(result.results),
            "No live search results",
          );
          evidence.search = {
            query,
            provider: result.provider,
            foundInSearch: result.results.some(({ url }) => isSource(url)),
          };
          return call(body, "guide-fetch", "web_fetch", { url: source });
        }
        case 5: {
          const plan = carePlan(output(body, "guide-fetch"));
          evidence.page = plan.evidence;
          savedText = original.text + plan.text;
          return call(body, "guide-update-note", "edit", {
            path: notePath,
            expectedRevision: original.revision,
            edits: [{ oldText: original.text, newText: savedText }],
          });
        }
        case 6:
          confirmWrite(body, "guide-update-note", savedText);
          evidence.savedText = savedText;
          evidence.answer =
            "I added a care plan for thyme and oregano to Plan the balcony, with a link to the RHS guide.";
          return reply(evidence.answer);
        default:
          throw new Error("Research is not ready or already finished");
      }
    } catch (error) {
      failure =
        error instanceof SyntaxError
          ? "Invalid Situate tool response"
          : error.message;
      throw error;
    }
  }
  return {
    respond,
    evidence,
    get failure() {
      return failure;
    },
  };
}
