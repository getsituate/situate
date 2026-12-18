import type { ConversationSnapshot } from "./native-conversation";
import { messageTokens } from "./compaction-runtime";

// Work from the live projection, never the older pages opened for reading.
export function estimatedContextTokens(
  snapshot: ConversationSnapshot,
): number | undefined {
  const { record, contextEstimate: estimate, messageOffset = 0 } = snapshot;
  const messages = record.messages;
  let start = 0;
  let tokens = 0;
  if (estimate) {
    start = estimate.messageCount - messageOffset;
    if (start < 0 || start > messages.length) return;
    tokens = estimate.tokens;
  } else {
    // After reopening, the last main response already includes cached input.
    for (let i = messages.length - 1; i >= 0; i--) {
      const message = messages[i];
      if (message.role !== "assistant") continue;
      const total = message.usage?.totalTokens;
      if (total && total > 0) {
        start = i + 1;
        tokens = total;
      }
      break;
    }
    if (!start && (messageOffset || record.runtime?.checkpoint)) return;
  }
  for (let i = start; i < messages.length; i++) {
    if (
      messages[i].role === "user" &&
      record.runtime?.pending.some(
        (input) =>
          input.state === "pending" &&
          snapshot.messageEntryIds?.[i] === `input-${input.id}`,
      )
    )
      continue;
    tokens += messageTokens(messages[i]);
  }
  if (snapshot.partialMessage) tokens += messageTokens(snapshot.partialMessage);
  return tokens;
}
