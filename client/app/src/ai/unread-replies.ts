import { shallowReactive } from "vue";
import { invoke } from "@tauri-apps/api/core";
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
  const latest = new Map<string, { entry: string; revision: number }>();
  const seen = new Set<string>();
  const saving = shallowReactive(new Set<string>());
  const pending = new Set<string>();
  let key: string | undefined;

  function persist() {
    if (!key) return;
    try {
      const local = [...replies].filter(
        ([, token]) => !token.startsWith("entry:"),
      );
      if (local.length) localStorage.setItem(key, JSON.stringify(local));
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
    const previous = replies.get(id);
    if (previous === token) return;
    if (token) replies.set(id, token);
    else replies.delete(id);
    if ([previous, token].some((value) => value && !value.startsWith("entry:")))
      persist();
  }

  async function observe(
    rows: { id: string; revision: number; replyEntryId?: string | null }[],
    refresh = false,
  ) {
    const changed: string[] = [];
    for (const { id, revision, replyEntryId: entry } of rows) {
      if (!entry) continue;
      const previous = latest.get(id);
      if (previous && previous.revision > revision) continue;
      if (previous?.entry === entry && previous.revision === revision) continue;
      latest.set(id, { entry, revision });
      if (previous?.entry !== entry) changed.push(id);
    }
    const ids = refresh ? [...latest.keys()] : changed;
    const entries = ids.map((id) => latest.get(id)!.entry);
    if (!entries.length) return;
    try {
      const read = await invoke<string[]>("ai_read_replies", {
        scope,
        entries,
      });
      for (const entry of read) seen.add(entry);
      ids.forEach((id, i) => {
        const entry = entries[i]!;
        if (
          latest.get(id)?.entry !== entry ||
          replies.get(id)?.startsWith("question:")
        )
          return;
        update(id, seen.has(entry) ? undefined : `entry:${entry}`);
      });
    } catch (error) {
      captureIncident("conversation", error, scope, false);
    }
  }

  function markRead(id: string, token: string) {
    if (replies.get(id) !== token) return;
    if (!token.startsWith("entry:")) return update(id);
    if (saving.has(token)) return;
    const entry = token.slice(6);
    saving.add(token);
    void invoke("ai_mark_reply_read", { scope, conversation: id, entry })
      .then(() => {
        seen.add(entry);
        if (replies.get(id) === token) update(id);
      })
      .catch((error) => {
        captureIncident("conversation", error, scope, true);
      })
      .finally(() => saving.delete(token));
  }

  function has(id: string) {
    const token = replies.get(id);
    return token !== undefined && !saving.has(token);
  }

  function forget(id: string) {
    latest.delete(id);
    update(id);
  }

  return { replies, has, update, ready, observe, markRead, forget };
}
