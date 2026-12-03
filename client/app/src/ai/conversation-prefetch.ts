import { invoke } from "@tauri-apps/api/core";

export function scheduleConversationPrefetch(
  scope: string,
  conversations: readonly string[],
): () => void {
  let stopped = false;
  let inFlight: string | undefined;
  async function warm() {
    for (const conversation of conversations) {
      if (stopped) return;
      try {
        inFlight = conversation;
        if (
          !(await invoke<boolean>("ai_conversation_prefetch", {
            scope,
            conversation,
          }))
        )
          return;
      } catch {
        return;
      } finally {
        inFlight = undefined;
      }
    }
  }
  const cancelSchedule = window.requestIdleCallback
    ? (() => {
        const task = window.requestIdleCallback(() => void warm());
        return () => window.cancelIdleCallback(task);
      })()
    : (() => {
        const task = window.setTimeout(() => void warm(), 250);
        return () => window.clearTimeout(task);
      })();
  return () => {
    stopped = true;
    cancelSchedule();
    if (inFlight)
      void invoke("ai_conversation_prefetch", {
        scope,
        conversation: inFlight,
        cancel: true,
      }).catch(() => {});
  };
}
