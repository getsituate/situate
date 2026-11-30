import { paneBounds, type LayoutAction } from "./actions";
import {
  selectedTab,
  tabTitle,
  type LayoutIntent,
  type LayoutState,
  type PaneAddress,
} from "./model";
import { currentEntry, type ViewTarget } from "./navigation";
import type { PaneEdge } from "./tree";

export type AgentLayoutChange =
  | { action: "rename_tab"; tabId: string; name: string }
  | { action: "close_tab" | "close_other_tabs"; tabId: string }
  | ({ action: "close_pane" } & PaneAddress)
  | ({ action: "pane_history"; direction: "back" | "forward" } & PaneAddress)
  | ({ action: "set_pane_maximized"; maximized: boolean } & PaneAddress);

export type ChatPlacement =
  | { kind: "current_pane" }
  | ({ kind: "existing_pane" } & PaneAddress)
  | {
      kind: "new_pane";
      edge: PaneEdge;
      tabId?: string;
      anchorPaneId?: string;
    }
  | { kind: "new_tab" };

export type ChatPlacementError =
  | "target_unavailable"
  | "unavailable"
  | "cancelled"
  | "tab_limit"
  | "pane_limit";

export type ChatPlacementResult =
  | { status: "opened"; destination: PaneAddress }
  | { status: ChatPlacementError };

export function chatPlacementIntent(
  state: LayoutState,
  target: Extract<ViewTarget, { kind: "conversation" }>,
  placement: ChatPlacement,
): LayoutIntent | undefined {
  if (placement.kind === "new_tab") return { type: "new-tab", target };
  const tab =
    "tabId" in placement && placement.tabId !== undefined
      ? state.tabs.find(({ id }) => id === placement.tabId)
      : selectedTab(state);
  if (!tab) return;
  const paneId =
    placement.kind === "existing_pane"
      ? placement.paneId
      : ((placement.kind === "new_pane" ? placement.anchorPaneId : undefined) ??
        tab.activePaneId);
  if (!tab.panes.some(({ id }) => id === paneId)) return;
  const address = { tabId: tab.id, paneId };
  return placement.kind === "new_pane"
    ? { type: "split", ...address, edge: placement.edge, target }
    : { type: "open", destination: address, target, revealExisting: false };
}

export function describeLayout(
  state: LayoutState,
  titleFor: (target: ViewTarget) => string,
  conversationId?: string,
) {
  const conversationPanes: PaneAddress[] = [];
  const tabs = state.tabs.map((tab) => ({
    id: tab.id,
    title: tabTitle(tab, titleFor).slice(0, 256),
    activePaneId: tab.activePaneId,
    maximizedPaneId: tab.maximizedPaneId,
    panes: paneBounds(tab.layout).map(
      ({ id, bounds: [left, top, right, bottom] }) => {
        const { navigation } = tab.panes.find((pane) => pane.id === id)!;
        const { target } = currentEntry(navigation);
        if (
          (target.kind === "conversation" ||
            target.kind === "new-conversation") &&
          target.conversationId === conversationId
        )
          conversationPanes.push({ tabId: tab.id, paneId: id });
        return {
          id,
          title: titleFor(target).slice(0, 256),
          kind: target.kind,
          bounds: { left, top, right, bottom },
          canGoBack: navigation.cursor > 0,
          canGoForward: navigation.cursor + 1 < navigation.entries.length,
        };
      },
    ),
  }));
  return { activeTabId: state.activeTabId, tabs, conversationPanes };
}

export function agentLayoutAction(
  state: LayoutState,
  change: AgentLayoutChange,
): LayoutAction | undefined {
  const tab = state.tabs.find(({ id }) => id === change.tabId);
  if (!tab) return;
  const tabId = tab.id;
  if ("paneId" in change && !tab.panes.some(({ id }) => id === change.paneId))
    return;
  switch (change.action) {
    case "rename_tab":
      return { type: "rename-tab", tabId, name: change.name };
    case "close_tab":
      return { type: "close-tab", tabId };
    case "close_other_tabs":
      return { type: "close-other-tabs", tabId };
    case "close_pane":
      return { type: "close-pane", tabId, paneId: change.paneId };
    case "pane_history":
      return {
        type: "history",
        tabId,
        paneId: change.paneId,
        delta: change.direction === "back" ? -1 : 1,
      };
    case "set_pane_maximized":
      return {
        type: "maximize",
        tabId,
        paneId: change.paneId,
        maximized: change.maximized,
      };
  }
}
