import type { LayoutAction } from "./actions";
import { tabTitle, type LayoutState, type PaneAddress } from "./model";
import { currentEntry, type ViewTarget } from "./navigation";
import { paneOrder } from "./tree";

export type AgentLayoutChange =
  | { action: "rename_tab"; tabId: string; name: string }
  | { action: "close_tab" | "close_other_tabs"; tabId: string }
  | ({ action: "close_pane" } & PaneAddress)
  | ({ action: "pane_history"; direction: "back" | "forward" } & PaneAddress)
  | ({ action: "set_pane_maximized"; maximized: boolean } & PaneAddress);

export function describeLayout(
  state: LayoutState,
  titleFor: (target: ViewTarget) => string,
) {
  return {
    activeTabId: state.activeTabId,
    tabs: state.tabs.map((tab) => ({
      id: tab.id,
      title: tabTitle(tab, titleFor).slice(0, 256),
      activePaneId: tab.activePaneId,
      maximizedPaneId: tab.maximizedPaneId,
      panes: paneOrder(tab.layout).map((id) => {
        const { navigation } = tab.panes.find((pane) => pane.id === id)!;
        return {
          id,
          title: titleFor(currentEntry(navigation).target).slice(0, 256),
          canGoBack: navigation.cursor > 0,
          canGoForward: navigation.cursor + 1 < navigation.entries.length,
        };
      }),
    })),
  };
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
