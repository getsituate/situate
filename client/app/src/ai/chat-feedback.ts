import { chatSound } from "../sounds/runtime";
import type { ChatState } from "./chat";
import type { ConversationSnapshot } from "./native-conversation";
import type { ToolActivity } from "./queue-runtime";

function activatedPlugin(tool: ToolActivity, runId: string) {
  const details = tool.result?.details;
  return (
    tool.runId === runId &&
    tool.name === "activate_plugin_changes" &&
    tool.state === "completed" &&
    details &&
    typeof details === "object" &&
    "activated" in details &&
    details.activated === true
  );
}

// One observer per conversation, independent of how many panes show it.
// Native taskActive also covers draft writes, so track actual runs separately.
export function conversationFeedback(
  chat: ChatState,
  unread: (token: string) => void,
) {
  let generation: string | undefined;
  let settled: string | undefined;
  let question: string | undefined;
  let failedAction: string | null | undefined;
  return (snapshot: ConversationSnapshot, pendingQuestion?: string) => {
    const run = snapshot.record.runtime?.runs.at(-1);
    if (generation !== snapshot.generation) {
      generation = snapshot.generation;
      settled = run?.state === "running" ? undefined : run?.id;
      question = pendingQuestion;
      failedAction = snapshot.questionBusy ? undefined : snapshot.actionId;
      return;
    }
    if (run && run.id === snapshot.retainedRunId && run.id !== settled) {
      settled = run.id;
      question = pendingQuestion;
      failedAction = snapshot.actionId;
      return;
    }
    const { actionId, error, questionBusy } = snapshot;
    if (
      chat.questionActionPending &&
      actionId &&
      actionId !== run?.id &&
      actionId !== failedAction &&
      !questionBusy &&
      error &&
      error !== "native.ai.response.stopped"
    ) {
      failedAction = actionId;
      chatSound("error", chat);
    }
    const asked = pendingQuestion && pendingQuestion !== question;
    question = pendingQuestion;
    if (asked) {
      unread(`question:${pendingQuestion}`);
      chatSound("question", chat);
    }
    if (
      !run ||
      run.id === settled ||
      snapshot.taskActive ||
      snapshot.questionBusy
    )
      return;
    if (run.state === "running" && snapshot.phase !== "persistenceFailed")
      return;
    settled = run.id;
    if (run.state === "interrupted" || pendingQuestion) return;
    if (run.state === "error" || snapshot.phase === "persistenceFailed") {
      chatSound("error", chat);
      return;
    }
    if (
      snapshot.phase !== "idle" ||
      chat.pending.some((input) => input.state === "pending")
    )
      return;
    const messages = snapshot.record.messages;
    const last = messages.at(-1);
    if (last?.role === "assistant" && chat.messages.at(-1)?.text.trim()) {
      const index = (snapshot.messageOffset ?? 0) + messages.length - 1;
      unread(
        snapshot.replyEntryId
          ? `entry:${snapshot.replyEntryId}`
          : `reply:${index}:${last.timestamp}:${run.id}`,
      );
    }
    chatSound(
      chat.toolActivity.some((tool) => activatedPlugin(tool, run.id))
        ? "plugin"
        : "reply",
      chat,
    );
  };
}
