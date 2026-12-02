import assert from "node:assert/strict";
import { test } from "node:test";
import {
  createResearchProvider,
  researchPrompt,
} from "./guide-research-provider.mjs";

const nypon =
  "https://www.ikea.com/gb/en/p/nypon-plant-pot-in-outdoor-grey-30395627/";
const foerenlig =
  "https://www.ikea.com/gb/en/p/foerenlig-plant-pot-in-outdoor-white-40535948/";

const textParts = (text) => [{ type: "text", text }];

function chat(provider) {
  const messages = [{ role: "user", content: researchPrompt }];
  const tools = ["web_search", "web_fetch"].map((name) => ({
    function: { name },
  }));
  const next = () => provider.respond({ messages, tools });
  let response = next();
  return {
    current: () => response.tool_calls[0].function,
    result(value) {
      messages.push(response, {
        role: "tool",
        tool_call_id: response.tool_calls[0].id,
        content: textParts(JSON.stringify(value)),
      });
      response = next();
      return response;
    },
  };
}

const search = (url) => ({
  provider: "exa",
  results: [{ title: "Plant pot", url }],
});
const page = (url, content) => ({
  requestedUrl: url,
  url,
  content,
  fetchedAt: 1796209200000,
});

test("the release's access check and title request do not consume a research step", () => {
  const provider = createResearchProvider();
  assert.equal(
    provider.respond({
      messages: [
        {
          role: "user",
          content: textParts(
            "Reply briefly to confirm that this connection can answer.",
          ),
        },
      ],
    }).content,
    "Connection ready.",
  );
  assert.equal(
    provider.respond({
      messages: [
        {
          role: "system",
          content: textParts(
            "Write a short conversation title summarizing the user's request.",
          ),
        },
        { role: "user", content: researchPrompt },
      ],
    }).content,
    "Planters for a small balcony",
  );
  assert.equal(chat(provider).current().name, "web_search");
  assert.deepEqual(provider.evidence.searches, []);
});

test("answer cites both result URLs and uses the fetched outside measurements", () => {
  const provider = createResearchProvider();
  const turn = chat(provider);
  assert.match(turn.current().arguments, /NYPON/u);
  turn.result(search(nypon));
  assert.match(turn.current().arguments, /40535948/u);
  turn.result(search(foerenlig));
  assert.deepEqual(JSON.parse(turn.current().arguments), { url: nypon });
  turn.result(page(nypon, "Inside diameter: 19 cm\nOutside diameter22 cm"));
  assert.deepEqual(JSON.parse(turn.current().arguments), { url: foerenlig });
  const answer = turn.result(
    page(foerenlig, "**Outside diameter:** 23 cm\nHeight: 18 cm"),
  ).content;
  assert.ok(answer.includes(`(${nypon}): 22 cm outside diameter`));
  assert.ok(answer.includes(`(${foerenlig}): 23 cm outside diameter`));
  assert.match(answer, /45 cm wide by 23 cm deep/u);
  assert.deepEqual(
    provider.evidence.pages.map((item) => item.excerpt),
    ["Outside diameter22 cm", "Outside diameter: 23 cm"],
  );
});

test("search errors, unrelated results and non-official URLs never produce a fetch or answer", () => {
  for (const [result, reason] of [
    [
      { error: "native.web.searchFailed" },
      /guide-search-0: native\.web\.searchFailed/u,
    ],
    [search(foerenlig), /did not return NYPON/],
    [search(nypon.replace("ikea.com", "ikea.example")), /did not return NYPON/],
  ]) {
    const provider = createResearchProvider();
    const turn = chat(provider);
    assert.throws(() => turn.result(result), reason);
    assert.equal(provider.evidence.answer, undefined);
    assert.equal(provider.evidence.searches.length, 0);
  }
});

test("missing, ambiguous, redirected or oversized outside dimensions cannot yield an answer", () => {
  for (const [fetched, reason] of [
    [page(nypon, "Inside diameter: 19 cm"), /unambiguous outside diameter/],
    [
      page(nypon, "Outside diameter: 21 cm\nOutside diameter: 22 cm"),
      /unambiguous outside diameter/,
    ],
    [
      { ...page(nypon, "Outside diameter: 22 cm"), url: foerenlig },
      /No IKEA UK product page/,
    ],
    [page(nypon, "Outside diameter: 26 cm"), /does not fit the depth/],
  ]) {
    const provider = createResearchProvider();
    const turn = chat(provider);
    turn.result(search(nypon));
    turn.result(search(foerenlig));
    assert.throws(() => turn.result(fetched), reason);
    assert.equal(provider.evidence.answer, undefined);
    assert.equal(provider.evidence.pages.length, 0);
  }
});
