import assert from "node:assert/strict";
import { completionTurn } from "./final-artifact-journeys.mjs";

export const researchPrompt =
  "My balcony has a space 60 cm wide by 25 cm deep. Search public UK manufacturer pages for two planters that fit side by side. Cite each page and verify the outside dimensions.";

const products = ["NYPON", "FÖRENLIG"];
export const queries = [
  "site:ikea.com/gb/en/p NYPON 30395627 plant pot IKEA UK",
  "site:ikea.com/gb/en/p FOERENLIG 40535948 plant pot IKEA UK",
];
const productPaths = [
  "/gb/en/p/nypon-plant-pot-in-outdoor-grey-30395627/",
  "/gb/en/p/foerenlig-plant-pot-in-outdoor-white-40535948/",
];

function manufacturerUrl(value, index) {
  const url = new URL(value);
  assert(
    url.origin === "https://www.ikea.com" &&
      !url.username &&
      !url.password &&
      url.pathname.replace(/\/?$/u, "/") === productPaths[index],
    `No IKEA UK product page for ${products[index]}`,
  );
  return url.origin + productPaths[index];
}

function selectUrl(result, index) {
  assert(
    ["keenable", "exa", "duckduckgo"].includes(result.provider) &&
      Array.isArray(result.results),
    `No live search results for ${products[index]}`,
  );
  for (const hit of result.results) {
    try {
      return manufacturerUrl(hit.url, index);
    } catch {
      // Other domains and variants are not sources for this comparison.
    }
  }
  throw new Error(`Live search did not return ${products[index]} on IKEA UK`);
}

function measurement(page, requestedUrl, index) {
  assert(
    page.requestedUrl === requestedUrl &&
      manufacturerUrl(page.url, index) === requestedUrl &&
      Number.isSafeInteger(page.fetchedAt) &&
      page.fetchedAt > 0 &&
      typeof page.content === "string",
    `No live manufacturer page for ${products[index]}`,
  );
  const text = page.content.replace(/[\*_`]/gu, "");
  const matches = [
    ...text.matchAll(
      /\boutside\s+diameter\s*:?\s*(\d{1,2}(?:\.\d{1,2})?)\s*cm\b/giu,
    ),
  ];
  assert(
    new Set(matches.map((match) => match[1])).size === 1,
    `No unambiguous outside diameter on ${products[index]} manufacturer page`,
  );
  const diameter = Number(matches[0][1]);
  assert(
    diameter > 0 && diameter <= 25,
    `${products[index]} does not fit the depth`,
  );
  return {
    name: products[index],
    url: requestedUrl,
    diameter,
    excerpt: matches[0][0],
    fetchedAt: page.fetchedAt,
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
  const matches = body.messages.filter(
    (message) => message.role === "tool" && message.tool_call_id === id,
  );
  assert(
    matches.length === 1 &&
      typeof matches[0].content === "string" &&
      matches[0].content,
    `Missing Situate result for ${id}`,
  );
  const content = matches[0].content;
  const result = /^native\.web\.[a-zA-Z]+$/u.test(content)
    ? { error: content }
    : JSON.parse(content);
  if (
    typeof result?.error === "string" &&
    /^native\.web\.[a-zA-Z]+$/u.test(result.error)
  )
    throw new Error(`Situate could not complete ${id}: ${result.error}`);
  assert(result && !result.error, `Situate could not complete ${id}`);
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

export function createResearchProvider() {
  const evidence = {
    provider:
      "Deterministic local Chat Completions; public search and fetch performed by Situate",
    searches: [],
    pages: [],
  };
  let phase = 0;
  let failure;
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
      return { role: "assistant", content: "Connection ready." };
    if (
      title &&
      typeof user?.content === "string" &&
      user.content.includes(researchPrompt)
    )
      return { role: "assistant", content: "Planters for a small balcony" };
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
      assert(
        user?.content === researchPrompt,
        "Unexpected fixture conversation",
      );
      assert(!failure, "Research already failed");
      assert(phase <= 4, "Research already finished");
      const step = phase++;
      if (step === 1 || step === 2) {
        const index = step - 1;
        const result = output(body, `guide-search-${index}`);
        const url = selectUrl(result, index);
        evidence.searches.push({
          query: queries[index],
          provider: result.provider,
          url,
        });
      }
      if (step === 3 || step === 4) {
        const index = step - 3;
        evidence.pages.push(
          measurement(
            output(body, `guide-fetch-${index}`),
            evidence.searches[index].url,
            index,
          ),
        );
      }
      if (step === 4) {
        const [first, second] = evidence.pages;
        const width =
          Math.round((first.diameter + second.diameter) * 100) / 100;
        assert(width <= 60, "The verified planters do not fit side by side");
        const depth = Math.max(first.diameter, second.diameter);
        evidence.fit = `Together: ${width} cm wide by ${depth} cm deep.`;
        evidence.answer = `Both round planters fit side by side:\n\n- [${first.name} — IKEA UK](${first.url}): ${first.diameter} cm outside diameter.\n- [${second.name} — IKEA UK](${second.url}): ${second.diameter} cm outside diameter.\n\n${evidence.fit}`;
        return { role: "assistant", content: evidence.answer };
      }
      if (step < 2)
        return call(body, `guide-search-${step}`, "web_search", {
          query: queries[step],
        });
      const index = step - 2;
      return call(body, `guide-fetch-${index}`, "web_fetch", {
        url: evidence.searches[index].url,
      });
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
