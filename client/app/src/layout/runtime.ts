import { t } from "@situate/localization";
import { invoke, isTauri } from "@tauri-apps/api/core";
import {
  defineAsyncComponent,
  effectScope,
  shallowReactive,
  shallowRef,
  watchEffect,
} from "vue";
import { ownsDictation } from "../dictation/runtime";
import type { PluginRuntime } from "../plugins/runtime";
import { guideViewId } from "../user-guide/guide";

const FileEditor = defineAsyncComponent(
  () => import("../files/FileEditor.vue"),
);
const Documents = defineAsyncComponent(
  () => import("../documents/DocumentsView.vue"),
);
const Activity = defineAsyncComponent(
  () => import("../scheduling/ActivityView.vue"),
);
const ChatPane = defineAsyncComponent(
  () => import("../components/ChatPane.vue"),
);
const SettingsView = defineAsyncComponent(
  () => import("../settings/SettingsView.vue"),
);
const UserGuide = defineAsyncComponent(
  () => import("../user-guide/GuideView.vue"),
);
const PluginManagement = defineAsyncComponent(
  () => import("../plugins/PluginManagement.vue"),
);
import {
  discardUnsentChat,
  workspaceChat,
  workspaceConversations,
} from "../ai/chat";
import {
  bindCoordinator,
  createUiCoordinator,
  createViewRegistry,
  resolveViewTarget,
  type ViewAvailability,
} from "./registry";
import { hasTemporaryChat } from "./model";
import { retainLayouts, workspaceLayout } from "./session";
import { currentEntry, type ViewTarget } from "./navigation";
import { createWorkspaceShortcuts } from "./workspace-shortcuts";

function createWorkspaceUi(workspaceId: string) {
  const session = workspaceLayout(workspaceId);
  const shortcuts = createWorkspaceShortcuts(workspaceId);
  const registry = createViewRegistry(workspaceId);
  const inventory = workspaceConversations(workspaceId);
  const retainedTitles = shallowReactive(
    new Map<string, ViewAvailability & { title?: string }>(),
  );
  let current = true;
  function revealRecovery(id: string) {
    const layout = session.state.document?.layout;
    if (!current || !layout || !inventory.isLocalDraft(id)) return;
    if (
      layout.tabs.some((tab) =>
        tab.panes.some((pane) => {
          const target = currentEntry(pane.navigation).target;
          return (
            target.kind === "new-conversation" && target.conversationId === id
          );
        }),
      )
    )
      return;
    const target = { kind: "new-conversation", conversationId: id } as const;
    const tab = layout.tabs.find((tab) => tab.id === layout.activeTabId);
    const pane = tab?.panes.find((pane) => pane.id === tab.activePaneId);
    if (
      pane &&
      currentEntry(pane.navigation).target.kind !== "empty" &&
      session.dispatch({ type: "new-tab", target })
    )
      return;
    if (
      pane &&
      currentEntry(pane.navigation).target.kind === "new-conversation"
    )
      return;
    session.dispatch({ type: "open", target });
  }
  async function loadTitle(conversation: string): Promise<void> {
    const previous = retainedTitles.get(conversation);
    const pending =
      previous?.status === "ready"
        ? { ...previous }
        : ({ status: "loading" } as const);
    retainedTitles.set(conversation, pending);
    const live = () => current && retainedTitles.get(conversation) === pending;
    try {
      const title = await invoke<unknown>("ai_conversation_title", {
        scope: workspaceId,
        conversation,
      });
      if (!live()) return;
      if (title !== null && typeof title !== "string")
        throw new Error("native.ai.conversation.versionInvalid");
      if (title === null) {
        const draft = await inventory.recoverMissingDraft(
          conversation,
          live,
          revealRecovery,
        );
        if (!live()) return;
        if (draft) {
          session.mapTargets((target) =>
            (target.kind === "conversation" ||
              target.kind === "new-conversation") &&
            target.conversationId === conversation
              ? { kind: "new-conversation", conversationId: draft }
              : target,
          );
        }
      }
      retainedTitles.set(
        conversation,
        title === null ? { status: "missing" } : { status: "ready", title },
      );
    } catch (error) {
      if (live())
        retainedTitles.set(conversation, {
          status: "error",
          error,
          retry: () => loadTitle(conversation),
        });
    }
  }
  registry.register({
    id: "files",
    title: () => t("navigation.files"),
    icon: "folder",
    component: FileEditor,
  });
  registry.register({
    id: "documents",
    title: () => t("documents.title"),
    icon: "notes",
    component: Documents,
  });
  registry.register({
    id: "activity",
    title: () => t("scheduling.title"),
    icon: "history",
    component: Activity,
  });
  registry.register({
    id: "settings",
    title: () => t("navigation.settings"),
    icon: "settings",
    component: SettingsView,
  });
  registry.register({
    id: guideViewId,
    title: () => t("userGuide.title"),
    icon: "book-open",
    component: UserGuide,
    settingsOnly: true,
  });
  registry.register({
    id: "plugins",
    title: () => t("navigation.plugins"),
    icon: "plugins",
    component: PluginManagement,
  });
  registry.register({
    id: "conversation",
    title: () => t("navigation.newChat"),
    icon: "chat",
    component: ChatPane,
    availability(target) {
      if (target.kind !== "conversation") return { status: "ready" };
      const id = target.conversationId;
      if (inventory.state.deletedConversationIds.has(id))
        return { status: "missing" };
      if (inventory.state.conversations.some((item) => item.id === id))
        return { status: "ready" };
      return retainedTitles.get(id) ?? { status: "loading" };
    },
  });
  const coordinator = createUiCoordinator(session, registry, titleFor);
  const unbind = bindCoordinator(coordinator);
  let previous = new Set<string>();
  const abandoned = new Set<string>();
  const dictationDetours = new Set<string>();
  let lastInventory = inventory.state.conversations;
  const chatEffects = effectScope(true);
  chatEffects.run(() => watchEffect(syncChats));
  function syncChats() {
    const { conversations, deletedConversationIds } = inventory.state;
    const refreshed = lastInventory !== conversations;
    lastInventory = conversations;
    session.forgetConversations(deletedConversationIds);
    const archiveRetries = inventory.archiveRetries;
    const durable = new Set(
      conversations
        .filter(
          (item) =>
            !archiveRetries.has(item.id) &&
            (!item.archived || inventory.state.archive.open),
        )
        .map((item) => item.id),
    );
    const layout = session.state.document?.layout;
    const retained = new Set(
      layout?.tabs.flatMap((tab) =>
        tab.panes.flatMap((pane) => {
          const target = currentEntry(pane.navigation).target;
          if (
            target.kind === "conversation" ||
            (target.kind === "new-conversation" &&
              !inventory.isLocalDraft(target.conversationId))
          )
            return [target.conversationId];
          return [];
        }),
      ),
    );
    for (const id of inventory.draftsOutsidePage(durable)) retained.add(id);
    for (const id of retainedTitles.keys())
      if (!retained.has(id) || deletedConversationIds.has(id))
        retainedTitles.delete(id);
    if (inventory.state.loaded || inventory.state.error) {
      for (const id of retained) {
        if (deletedConversationIds.has(id)) continue;
        const lookup = retainedTitles.get(id);
        if (!durable.has(id) && (!lookup || refreshed)) void loadTitle(id);
        if (lookup?.status === "ready") durable.add(id);
      }
    }
    const currentIds = new Set(
      layout?.tabs.flatMap((tab) =>
        tab.panes.flatMap((pane) => {
          const { entries, cursor } = pane.navigation;
          return entries.flatMap(({ target }, index) => {
            if (target.kind !== "new-conversation") return [];
            const next = entries[index + 1]?.target;
            // An unpublished draft remains reachable after a detour into management.
            return index === cursor ||
              (next?.kind === "view" &&
                ["settings", "plugins", guideViewId].includes(next.viewId))
              ? [target.conversationId]
              : [];
          });
        }),
      ),
    );
    for (const id of previous) if (!currentIds.has(id)) abandoned.add(id);
    previous = currentIds;
    const discarded = new Set<string>();
    for (const id of abandoned) {
      if (
        currentIds.has(id) ||
        durable.has(id) ||
        deletedConversationIds.has(id)
      ) {
        abandoned.delete(id);
        dictationDetours.delete(id);
        continue;
      }
      if (ownsDictation(workspaceId, id)) {
        dictationDetours.add(id);
        continue;
      }
      // Transcription can finish before the user returns to the draft.
      if (dictationDetours.has(id) && layout && hasTemporaryChat(layout, id))
        continue;
      dictationDetours.delete(id);
      const chat = workspaceChat(workspaceId, id).state;
      if (!chat.ephemeral) {
        abandoned.delete(id);
        continue;
      }
      if (chat.running || chat.unsaved) continue;
      if (discardUnsentChat(workspaceId, id)) {
        discarded.add(id);
        abandoned.delete(id);
      }
    }
    session.mapTargets((target) => {
      if (target.kind !== "new-conversation") return target;
      if (durable.has(target.conversationId))
        return { kind: "conversation", conversationId: target.conversationId };
      return discarded.has(target.conversationId) ? { kind: "empty" } : target;
    });
  }
  const pluginRuntime = shallowRef<PluginRuntime>();
  let inventoryTimer: ReturnType<typeof setInterval> | undefined;
  let stopPluginLayout: (() => void) | undefined;
  const plugins = isTauri()
    ? import("../plugins/runtime").then(({ createPluginRuntime }) => {
        if (!current) return undefined;
        const runtime = createPluginRuntime({
          scope: workspaceId,
          registry,
          coordinator,
          shortcuts,
          isCurrent: () => current,
        });
        pluginRuntime.value = runtime;
        inventoryTimer = setInterval(() => {
          void runtime.synchronizeInventory().catch(() => undefined);
        }, 2000);
        let installations = new Map<string, string | undefined>();
        stopPluginLayout = watchEffect(() => {
          if (runtime.state.status !== "ready") return;
          const plugins = runtime.state.plugins;
          const retained = plugins
            .filter(
              (plugin) =>
                !installations.has(plugin.id) ||
                installations.get(plugin.id) === plugin.incarnation,
            )
            .map((plugin) => plugin.id);
          installations = new Map(
            plugins.map((plugin) => [plugin.id, plugin.incarnation]),
          );
          session.retainPluginViews(retained);
          session.synchronizePluginIncarnations(
            Object.fromEntries(
              plugins.flatMap((plugin) =>
                plugin.incarnation ? [[plugin.id, plugin.incarnation]] : [],
              ),
            ),
          );
        });
        return runtime;
      })
    : undefined;
  void plugins?.catch(() => undefined);
  function titleFor(target: ViewTarget): string {
    if (
      target.kind === "empty" ||
      resolveViewTarget(target, registry, pluginRuntime.value?.state.plugins)
        .status === "missing"
    )
      return t("layoutHost.newTab");
    if (target.kind === "new-conversation") return t("navigation.newChat");
    if (target.kind === "conversation") {
      const id = target.conversationId;
      const title =
        inventory.state.conversations.find((item) => item.id === id)?.title ??
        inventory.openedTitle(id) ??
        retainedTitles.get(id)?.title;
      return title === undefined
        ? t("layoutHost.conversation")
        : title || t("navigation.newChat");
    }
    if (target.viewId === "files" && target.contentId)
      return target.contentId.split("/").at(-1)!;
    return (
      registry.definitions.get(target.viewId)?.title() ??
      t("layoutHost.viewUnavailable")
    );
  }
  return {
    session,
    registry,
    coordinator,
    shortcuts,
    plugins,
    get themes() {
      return pluginRuntime.value?.themes ?? [];
    },
    titleFor,
    dispose() {
      current = false;
      shortcuts.stop();
      if (inventoryTimer) clearInterval(inventoryTimer);
      stopPluginLayout?.();
      chatEffects.stop();
      void plugins
        ?.then((runtime) => runtime?.dispose())
        .catch(() => undefined);
      unbind();
    },
  };
}
export type WorkspaceUi = ReturnType<typeof createWorkspaceUi>;
const workspaces = new Map<string, WorkspaceUi>();
export function workspaceUi(workspaceId: string): WorkspaceUi {
  let ui = workspaces.get(workspaceId);
  if (!ui) {
    ui = createWorkspaceUi(workspaceId);
    workspaces.set(workspaceId, ui);
  }
  return ui;
}
export function workspacePlugins(workspaceId: string) {
  return workspaces.get(workspaceId)?.plugins;
}
export function retainWorkspaceUi(workspaceIds: readonly string[]): void {
  for (const [id, ui] of workspaces)
    if (!workspaceIds.includes(id)) {
      ui.dispose();
      workspaces.delete(id);
    }
  retainLayouts(workspaceIds);
}
