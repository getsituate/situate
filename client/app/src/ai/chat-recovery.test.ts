import { expect, test } from "vitest";
import { investigationContext } from "./chat-recovery";
import { workBlocks } from "./work-blocks";
import type { RuntimeEvent } from "./queue-runtime";

function events(...entries: [string, unknown][]): RuntimeEvent[] {
  return entries.map(([type, data], sequence) => ({
    id: `e${sequence}`,
    runId: "run",
    sequence,
    type,
    data,
  }));
}
const start = [
  "work_block_start",
  { workId: "run", startMessageCount: 1 },
] as const;
const end = [
  "work_block_end",
  {
    workId: "run",
    startMessageCount: 1,
    messageCount: 4,
    durationMs: 42,
    outcome: "cancelled",
  },
] as const;
const tool = {
  toolCallId: "read",
  pluginId: "board",
  pluginName: "Board",
  name: "board_read",
  args: { value: "private-content" },
};
const startCall = ["tool_execution_start", { toolCallId: "read" }] as const;
const toolError = {
  toolCallId: "read",
  outcome: "observed",
  isError: true,
  result: {
    content: [{ type: "text", text: "native.board.permissionDenied" }],
  },
};

test("retains separate action and model failures for older work marked cancelled", () => {
  const [work] = workBlocks(
    events(
      [...start],
      ["tool_intent", tool],
      [...startCall],
      ["tool_execution_end", toolError],
      ["model_intent", { kind: "main", requestId: "answer" }],
      [...end],
      [
        "execution_finished",
        { state: "error", error: "native.ai.protocol.providerRejected" },
      ],
    ),
  );
  expect(work?.outcome).toBe("error");
  expect(work?.issues).toEqual([
    {
      kind: "action",
      id: "e1",
      pluginId: "board",
      pluginName: "Board",
      action: "board_read",
      outcome: "failed",
      accessDenied: true,
    },
    {
      kind: "response",
      id: "response",
      error: "native.ai.protocol.providerRejected",
    },
  ]);
  const issue = work?.issues?.[0];
  expect(issue?.kind === "action" && investigationContext(issue)).toEqual({
    pluginId: "board",
    action: "board_read",
    evidence: "chat.recoveryEvidenceAccessDenied",
  });
});

test("a dispatched action with no result stays unconfirmed after reopening, without a model failure", () => {
  const [work] = workBlocks(
    events([...start], ["tool_intent", tool], [...startCall]),
    3,
  );
  expect(work?.outcome).toBe("interrupted");
  expect(work?.issues).toEqual([
    expect.objectContaining({ kind: "action", outcome: "unconfirmed" }),
  ]);
});

test("a successful repeat of the same read settles the observed error, unlike a final answer alone", () => {
  const attempt = events(
    [...start],
    ["tool_intent", tool],
    [...startCall],
    ["tool_execution_end", toolError],
    ["model_completed", { kind: "main", stopReason: "stop" }],
  );
  expect(workBlocks(attempt, 4)[0]?.issues).toHaveLength(1);
  const retried = events(
    ...attempt.map(({ type, data }): [string, unknown] => [type, data]),
    ["tool_intent", { ...tool, toolCallId: "retry" }],
    [
      "tool_execution_end",
      { toolCallId: "retry", outcome: "observed", isError: false },
    ],
  );
  expect(workBlocks(retried, 6)[0]?.issues).toBeUndefined();
});

test("reused provider call IDs do not hide failures on a different target", () => {
  const [work] = workBlocks(
    events(
      [...start],
      ["tool_intent", tool],
      [...startCall],
      ["tool_execution_end", toolError],
      ["tool_intent", { ...tool, args: { value: "different" } }],
      [...startCall],
      ["tool_execution_end", { ...toolError, isError: false }],
      [...end],
    ),
  );
  expect(work?.issues).toEqual([
    expect.objectContaining({ kind: "action", id: "e1", outcome: "failed" }),
  ]);
});

test("reopening an unfinished main request exposes response recovery", () => {
  const [work] = workBlocks(
    events([...start], ["model_intent", { kind: "main", requestId: "main" }]),
    3,
  );
  expect(work?.issues).toEqual([
    {
      kind: "response",
      id: "response",
      error: "native.ai.response.interrupted",
    },
  ]);
});

test("a failed continuation retains its recovery path without a live action event", () => {
  const [work] = workBlocks(
    events(
      ["work_block_start", { ...start[1], resumesRunId: "previous" }],
      [...end],
      [
        "execution_finished",
        { state: "error", error: "instructions-unavailable" },
      ],
    ),
  );
  expect(work?.issues).toEqual([
    {
      kind: "response",
      id: "response",
      error: "ai.theResponseFailedCheckAIAccessReconnectIfYour",
    },
  ]);
});

test("background model requests and user stops do not produce a response issue", () => {
  for (const [kind, state] of [
    ["comment", "error"],
    ["main", "interrupted"],
  ]) {
    const [work] = workBlocks(
      events(
        [...start],
        ["model_intent", { kind, requestId: "request" }],
        [...end],
        [
          "execution_finished",
          { state, error: "native.ai.protocol.providerRejected" },
        ],
      ),
    );
    expect(work?.issues).toBeUndefined();
  }
});
