import assert from "node:assert/strict";
import { test } from "node:test";
import {
  capturePrompt,
  createResearchProvider,
  notePath,
  query,
  researchPrompt,
} from "./guide-research-provider.mjs";

const source =
  "https://www.rhs.org.uk/advice/grow-your-own/containers/june-edible-container-idea";
const initialText =
  "# Plan the balcony\n\n- Direct sun most of the afternoon\n- One deep planter for two culinary herbs\n";
const fetched = {
  requestedUrl: source,
  url: source,
  fetchedAt: 1796209200000,
  content:
    "Thyme, rosemary or oregano. Choose a sunny, sheltered spot. Use a container at least 20cm (8in) deep with drainage holes. Plant 15-20cm (6-8in) apart. Water the plants when the compost dries out.",
};
const search = (results = [{ url: source }]) => ({ provider: "exa", results });

function chat(provider) {
  const messages = [];
  const tools = ["read", "write", "edit", "web_search", "web_fetch"].map(
    (name) => ({ function: { name } }),
  );
  const respond = () => provider.respond({ messages, tools });
  let response;
  return {
    send(content) {
      messages.push({ role: "user", content });
      response = respond();
      return response;
    },
    tool() {
      const { name, arguments: args } = response.tool_calls[0].function;
      return { name, args: JSON.parse(args) };
    },
    result(value) {
      messages.push(response, {
        role: "tool",
        tool_call_id: response.tool_calls[0].id,
        content: [{ type: "text", text: JSON.stringify(value) }],
      });
      response = respond();
      return response;
    },
  };
}

const receipt = (after) => ({
  change: { path: notePath, after, afterRevision: "saved" },
});

function startResearch(provider) {
  const turn = chat(provider);
  turn.send(capturePrompt);
  assert.deepEqual(turn.tool(), {
    name: "write",
    args: { path: notePath, text: initialText, expectedRevision: null },
  });
  assert.match(
    turn.result(receipt(initialText)).content,
    /saved your balcony details/u,
  );
  turn.send(researchPrompt);
  assert.deepEqual(turn.tool(), { name: "read", args: { path: notePath } });
  turn.result({ path: notePath, text: initialText, revision: "existing" });
  assert.deepEqual(turn.tool(), { name: "web_search", args: { query } });
  return turn;
}

test("the release's access check and title request do not consume a note step", () => {
  const provider = createResearchProvider();
  assert.equal(
    provider.respond({
      messages: [
        {
          role: "user",
          content: [
            {
              type: "text",
              text: "Reply briefly to confirm that this connection can answer.",
            },
          ],
        },
      ],
    }).content,
    "Connection ready.",
  );
  assert.equal(
    provider.respond({
      messages: [
        { role: "system", content: "Write a short conversation title." },
        { role: "user", content: capturePrompt },
      ],
    }).content,
    "Herbs for a sunny balcony",
  );
  startResearch(provider);
});

test("the live care advice updates the same note and is only reported saved after the receipt", () => {
  const provider = createResearchProvider();
  const turn = startResearch(provider);
  turn.result(search());
  assert.deepEqual(turn.tool(), { name: "web_fetch", args: { url: source } });
  turn.result({
    ...fetched,
    content: fetched.content.replace("20cm (8in) deep", "25cm deep"),
  });
  const { name, args } = turn.tool();
  assert.equal(name, "edit");
  assert.equal(args.path, notePath);
  assert.equal(args.expectedRevision, "existing");
  assert.equal(args.edits[0].oldText, initialText);
  const text = args.edits[0].newText;
  assert.ok(text.startsWith(initialText));
  assert.match(text, /25 cm deep with drainage holes/u);
  assert.match(text, /15–20 cm apart/u);
  assert.ok(text.includes(source));
  assert.equal(provider.evidence.savedText, undefined);
  assert.match(turn.result(receipt(text)).content, /added a care plan/u);
  assert.equal(provider.evidence.savedText, text);
  assert.equal(provider.evidence.search.foundInSearch, true);
});

test("a missing result can fetch the known source, but unsupported or redirected advice cannot be saved", () => {
  for (const [page, error] of [
    [{ ...fetched, content: "Some garden advice." }, /did not confirm/u],
    [{ ...fetched, url: "https://example.test/guide" }, /No live RHS/u],
  ]) {
    const provider = createResearchProvider();
    const turn = startResearch(provider);
    turn.result(search([{ url: "https://example.test/guide" }]));
    assert.deepEqual(turn.tool(), { name: "web_fetch", args: { url: source } });
    assert.equal(provider.evidence.search.foundInSearch, false);
    assert.throws(() => turn.result(page), error);
    assert.equal(provider.evidence.savedText, undefined);
  }
});

test("search or save errors cannot produce a success reply", () => {
  const failedSearch = createResearchProvider();
  assert.throws(
    () =>
      startResearch(failedSearch).result({ error: "native.web.searchFailed" }),
    /native\.web\.searchFailed/u,
  );
  assert.equal(failedSearch.evidence.answer, undefined);
  const failedSave = createResearchProvider();
  const turn = startResearch(failedSave);
  turn.result(search());
  turn.result(fetched);
  assert.throws(() => turn.result({ isError: true }), /guide-update-note/u);
  assert.equal(failedSave.evidence.answer, undefined);
});
