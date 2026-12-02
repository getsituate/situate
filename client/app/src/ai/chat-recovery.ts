import type { RuntimeEvent } from "./queue-runtime";
import { modelRequestError } from "./request-errors";

export type ActionIssue = {
  kind: "action";
  id: string;
  pluginId: string;
  pluginName: string;
  action: string;
  outcome: "failed" | "unconfirmed";
  accessDenied: boolean;
};

export type ChatIssue =
  ActionIssue | { kind: "response"; id: string; error: string };

export function workIssues(
  events: readonly RuntimeEvent[],
  unfinished: boolean,
): ChatIssue[] {
  const attempts: ActionAttempt[] = [];
  const calls = new Map<string, ActionAttempt>();
  const pending = new Set<string>();
  let responseError: string | undefined;
  let resuming = false;
  let finished = false;
  for (const event of events) {
    if (!event.data || typeof event.data !== "object") continue;
    const data = event.data as Record<string, unknown>;
    const callId =
      typeof data.toolCallId === "string" ? data.toolCallId : undefined;
    switch (event.type) {
      case "tool_intent": {
        if (callId) calls.delete(callId);
        if (
          callId &&
          typeof data.pluginId === "string" &&
          data.pluginId &&
          typeof data.name === "string" &&
          data.name
        ) {
          const attempt: ActionAttempt = {
            started: false,
            args: JSON.stringify(data.args),
            issue: {
              kind: "action",
              id: event.id,
              pluginId: data.pluginId,
              pluginName:
                typeof data.pluginName === "string" && data.pluginName
                  ? data.pluginName
                  : data.pluginId,
              action: data.name,
              outcome: "failed",
              accessDenied: false,
            },
          };
          attempts.push(attempt);
          calls.set(callId, attempt);
        }
        break;
      }
      case "tool_execution_start": {
        const call = callId && calls.get(callId);
        if (call) call.started = true;
        break;
      }
      case "tool_execution_end": {
        const call = callId && calls.get(callId);
        if (call) call.ended = data as End;
        break;
      }
      case "model_intent":
        if (data.kind === "main" && typeof data.requestId === "string")
          pending.add(data.requestId);
        break;
      case "model_completed":
        if (data.kind === "main" && typeof data.requestId === "string")
          pending.delete(data.requestId);
        break;
      case "work_block_start":
        resuming ||= typeof data.resumesRunId === "string";
        break;
      case "execution_finished":
        finished = true;
        if (
          data.state === "error" &&
          (pending.size || resuming) &&
          typeof data.error === "string" &&
          !data.error.startsWith("native.ai.response.stopped")
        )
          responseError =
            data.error === "native.ai.response.invalid"
              ? data.error
              : (modelRequestError(data.error) ??
                (resuming
                  ? "ai.theResponseFailedCheckAIAccessReconnectIfYour"
                  : undefined));
        break;
    }
  }
  if (unfinished && !finished && (pending.size || resuming))
    responseError = "native.ai.response.interrupted";
  const confirmed = new Set<string>();
  const issues: ChatIssue[] = [];
  for (const { started, ended, issue, args } of attempts.reverse()) {
    const key = JSON.stringify([issue.pluginId, issue.action, args]);
    if (
      ended?.outcome === "unknown" ||
      (started && !ended) ||
      (ended?.isError === true && unconfirmed(ended.result))
    ) {
      issues.push({ ...issue, outcome: "unconfirmed" });
    } else if (ended?.isError === true && !confirmed.has(key)) {
      issues.push({ ...issue, accessDenied: accessDenied(ended.result) });
    } else if (
      ended?.outcome === "observed" &&
      ended.isError === false &&
      args !== undefined
    ) {
      confirmed.add(key);
    }
  }
  issues.reverse();
  if (responseError)
    issues.push({ kind: "response", id: "response", error: responseError });
  return issues;
}

type End = { outcome?: unknown; isError?: unknown; result?: unknown };
type ActionAttempt = {
  started: boolean;
  ended?: End;
  issue: ActionIssue;
  args?: string;
};
function reportedCode(result: unknown, pattern: RegExp): boolean {
  const { content, details } =
    (result as { content?: unknown; details?: { error?: unknown } } | null) ??
    {};
  return (
    (typeof details?.error === "string" && pattern.test(details.error)) ||
    (Array.isArray(content) &&
      content.some(
        (block) =>
          block?.type === "text" &&
          typeof block.text === "string" &&
          pattern.test(block.text),
      ))
  );
}
function accessDenied(result: unknown): boolean {
  return reportedCode(result, /^native\.[a-z]+\.permissionDenied$/);
}
function unconfirmed(result: unknown): boolean {
  const observations = (
    result as { details?: { observations?: unknown } } | null
  )?.details?.observations;
  return (
    (Array.isArray(observations) &&
      observations.some((item) => item?.uncertain === true)) ||
    reportedCode(
      result,
      /^native\.[a-z]+\.(?:outcomeUnknown|apiOutcomeUnknown)$/,
    )
  );
}

const identifier = /^[a-zA-Z0-9._:-]{1,160}$/;
export function investigationContext(issue: ActionIssue) {
  if (!identifier.test(issue.pluginId) || !identifier.test(issue.action))
    return;
  return {
    pluginId: issue.pluginId,
    action: issue.action,
    evidence:
      issue.outcome === "unconfirmed"
        ? "chat.recoveryEvidenceUnconfirmed"
        : issue.accessDenied
          ? "chat.recoveryEvidenceAccessDenied"
          : "chat.recoveryEvidenceUnknown",
  } as const;
}
