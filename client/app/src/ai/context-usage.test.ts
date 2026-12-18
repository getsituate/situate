import { expect, test } from "vitest";
import { emptyRuntime } from "./queue-runtime";
import { estimatedContextTokens } from "./context-usage";
import { contextThreshold } from "./compaction-runtime";
import type { ConversationSnapshot } from "./native-conversation";
function snapshot(): ConversationSnapshot {
  return {
    version: 1,
    generation: "test",
    position: 1,
    taskActive: false,
    phase: "idle",
    error: null,
    record: {
      version: 2,
      id: "test",
      title: "Test",
      revision: 0,
      draft: "",
      messages: [],
    },
  };
}
test("the summary threshold reserves output and leaves headroom", () => {
  expect(contextThreshold(1050000, 128000)).toBe(691500);
  expect(contextThreshold(128000, 64000)).toBe(72000);
});
test("the native estimate covers earlier pages, not later responses or tool results", () => {
  const view = snapshot();
  view.messageOffset = 40;
  view.contextEstimate = {
    tokens: 700,
    messageCount: 41,
    window: 5000,
    threshold: 3000,
  };
  view.record.messages = [
    { role: "user", timestamp: 1, content: "Original request" },
    {
      role: "assistant",
      timestamp: 2,
      usage: null,
      stopReason: "stop",
      content: [{ type: "text", text: "abc" }],
    },
  ];
  expect(estimatedContextTokens(view)).toBe(717);
  view.record.messages.push({
    role: "toolResult",
    toolCallId: "c",
    toolName: "read",
    timestamp: 3,
    isError: false,
    content: [{ type: "text", text: "abcdef" }],
  });
  expect(estimatedContextTokens(view)).toBe(735);
});
test("a queued follow-up does not consume context until admitted", () => {
  const view = snapshot();
  view.record.runtime = emptyRuntime();
  view.record.runtime.pending.push({
    id: "next",
    kind: "followUp",
    state: "pending",
    text: "Later",
    attachments: [],
    timestamp: 1,
  });
  view.messageEntryIds = ["input-next"];
  view.record.messages.push({ role: "user", timestamp: 1, content: "Later" });
  expect(estimatedContextTokens(view)).toBe(0);
  view.record.runtime.pending = [];
  expect(estimatedContextTokens(view)).toBe(18);
});
test("reopening uses only the last response, not cumulative billing or a partial page", () => {
  const view = snapshot();
  expect(estimatedContextTokens(view)).toBe(0);
  view.messageOffset = 900;
  expect(estimatedContextTokens(view)).toBeUndefined();
  for (const totalTokens of [45000, 2000])
    view.record.messages.push({
      role: "assistant",
      timestamp: 1,
      stopReason: "stop",
      content: [],
      usage: {
        totalTokens,
        input: null,
        output: null,
        cacheRead: null,
        cacheWrite: null,
      },
    });
  expect(estimatedContextTokens(view)).toBe(2000);
});
