import { invoke, isTauri } from "@tauri-apps/api/core";
import { listenInWindow } from "../window-events";
import { workspaceCoordinator } from "../layout/registry";
import type {
  AgentLayoutChange,
  ChatPlacement,
  ChatPlacementResult,
} from "../layout/agent-layout";

type Navigation =
  | { type: "open_view"; arguments: { viewId: string } }
  | {
      type: "reveal_content";
      arguments: { viewId: string; contentId: string; revision?: string };
    }
  | { type: "open_conversation"; arguments: { conversationId: string } }
  | {
      type: "place_chat";
      arguments: { conversationId: string; placement: ChatPlacement };
    }
  | { type: "inspect_workspace_layout"; arguments: { conversationId: string } }
  | {
      type: "change_workspace_layout";
      arguments: { change: AgentLayoutChange };
    };

export async function startNativePresentation(): Promise<() => void> {
  if (!isTauri()) return () => {};
  const pending = new Map<string, AbortController>();
  let disposed = false;
  async function navigate(id: string, scope: string) {
    if (disposed || pending.has(id)) return;
    const controller = new AbortController();
    pending.set(id, controller);
    let changed = false;
    let details: {
      layout?: unknown;
      status?: string;
      placement?: ChatPlacementResult;
    } = {};
    let ok: boolean;
    try {
      const action = await invoke<Navigation>("ai_presentation_take", {
        scope,
        id,
      });
      controller.signal.throwIfAborted();
      const coordinator = workspaceCoordinator(scope);
      if (!coordinator) throw new Error("layoutHost.workspaceUnavailable");
      const guard = {
        signal: controller.signal,
        isCurrent: () =>
          !disposed && workspaceCoordinator(scope) === coordinator,
      };
      if (action.type === "reveal_content") {
        changed = await coordinator.reveal(
          action.arguments.viewId,
          action.arguments.contentId,
          action.arguments.revision,
          guard,
        );
      } else if (action.type === "open_view") {
        changed = await coordinator.open(
          { kind: "view", viewId: action.arguments.viewId },
          undefined,
          guard,
        );
      } else if (action.type === "open_conversation") {
        changed = await coordinator.open(
          {
            kind: "conversation",
            conversationId: action.arguments.conversationId,
          },
          undefined,
          guard,
        );
      } else if (action.type === "place_chat") {
        const placement = await coordinator.placeChat(
          action.arguments.conversationId,
          action.arguments.placement,
          guard,
        );
        details = { placement };
        changed = placement.status === "opened";
      } else if (action.type === "inspect_workspace_layout") {
        const layout = coordinator.inspectLayout(
          guard,
          action.arguments.conversationId,
        );
        if (!layout) throw new Error("layoutHost.workspaceUnavailable");
        details = { layout };
      } else if (action.type === "change_workspace_layout") {
        const status = document.querySelector("dialog[open]")
          ? "unavailable"
          : await coordinator.changeLayout(action.arguments.change, guard);
        details = { status };
        changed = status === "applied";
      } else throw new Error("layoutHost.invalidNavigationArguments");
      controller.signal.throwIfAborted();
      ok = guard.isCurrent();
    } catch {
      ok = false;
    } finally {
      pending.delete(id);
    }
    await invoke("ai_presentation_ack", {
      scope,
      id,
      result: { ok, changed, ...(ok ? details : {}) },
    }).catch(() => undefined);
  }
  const stopRequests = await listenInWindow<{ id: string; scope: string }>(
    "ai-presentation",
    ({ payload }) => void navigate(payload.id, payload.scope),
  );
  let stopCancellation: () => void;
  try {
    stopCancellation = await listenInWindow<{ id: string }>(
      "ai-presentation-cancel",
      ({ payload }) => pending.get(payload.id)?.abort(),
    );
  } catch (error) {
    disposed = true;
    stopRequests();
    for (const controller of pending.values()) controller.abort();
    throw error;
  }
  return () => {
    disposed = true;
    stopRequests();
    stopCancellation();
    for (const controller of pending.values()) controller.abort();
    pending.clear();
  };
}
