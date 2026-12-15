import { shallowReactive } from "vue";
import { captureIncident } from "../errors/runtime";

export function unreadReplies(scope: string) {
  const key = "situate.unread.v1:" + scope;
  const replies = shallowReactive(new Map<string, string>());
  let writable = true;
  try {
    const saved = localStorage.getItem(key);
    if (saved) {
      const entries: unknown = JSON.parse(saved);
      if (
        !Array.isArray(entries) ||
        !entries.every(
          (item) =>
            Array.isArray(item) &&
            item.length === 2 &&
            item.every((value) => typeof value === "string"),
        )
      )
        throw new Error("Invalid unread reply index");
      for (const [id, token] of entries) replies.set(id, token);
    }
  } catch (error) {
    writable = false;
    captureIncident("conversation", error, scope, false);
  }

  function update(id: string, token?: string) {
    if (replies.get(id) === token) return;
    if (token) replies.set(id, token);
    else replies.delete(id);
    if (!writable) return;
    try {
      if (replies.size) localStorage.setItem(key, JSON.stringify([...replies]));
      else localStorage.removeItem(key);
    } catch (error) {
      captureIncident("conversation", error, scope, false);
    }
  }

  return { replies, update };
}
