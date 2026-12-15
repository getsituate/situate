import { shallowReactive } from "vue";
import { captureIncident } from "../errors/runtime";

async function storageKey(scope: string) {
  // Desktop scopes can contain the full workspace path.
  const hash = await crypto.subtle.digest(
    "SHA-256",
    new TextEncoder().encode(scope),
  );
  return (
    "situate.unread.v1:" +
    Array.from(new Uint8Array(hash), (byte) =>
      byte.toString(16).padStart(2, "0"),
    ).join("")
  );
}

export function unreadReplies(scope: string) {
  const replies = shallowReactive(new Map<string, string>());
  const pending = new Set<string>();
  let key: string | undefined;

  function persist() {
    if (!key) return;
    try {
      if (replies.size) localStorage.setItem(key, JSON.stringify([...replies]));
      else localStorage.removeItem(key);
    } catch (error) {
      captureIncident("conversation", error, scope, false);
    }
  }

  async function restore() {
    if (!globalThis.crypto?.subtle) return;
    const name = await storageKey(scope);
    const saved = localStorage.getItem(name);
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
      for (const [id, token] of entries) {
        if (!pending.has(id)) replies.set(id, token);
      }
    }
    key = name;
    if (pending.size) persist();
  }

  let restoring = true;
  const ready = restore()
    .catch((error) => {
      captureIncident("conversation", error, scope, false);
    })
    .finally(() => {
      restoring = false;
      pending.clear();
    });

  function update(id: string, token?: string) {
    if (restoring) pending.add(id);
    if (replies.get(id) === token) return;
    if (token) replies.set(id, token);
    else replies.delete(id);
    persist();
  }

  return { replies, update, ready };
}
