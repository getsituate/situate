import {
  currentEntry,
  normalizeNavigation,
  retainPresentation,
  sameTarget,
  traverse,
  visit,
  type NavigationEntry,
  type PaneNavigation,
  type PresentationValue,
  type ViewTarget,
} from "./navigation";
import {
  insertPane,
  paneOrder,
  removePane,
  resizeSplit,
  type LayoutNode,
  type PaneEdge,
} from "./tree";

import {
  MAX_CLOSED_TABS,
  MAX_OPEN_TABS,
  MAX_PANES_PER_TAB,
  MAX_NAVIGATION_ENTRIES,
} from "./limits";

export interface FilesState {
  readonly target: Extract<ViewTarget, { kind: "view" }> & {
    readonly viewId: "files";
  };
  readonly presentation: PresentationValue;
  readonly entryId?: string;
}

export interface Pane {
  readonly id: string;
  readonly navigation: PaneNavigation;
  readonly lastFiles?: FilesState;
}

function filesState(entry: NavigationEntry): FilesState | undefined {
  return entry.target.kind === "view" && entry.target.viewId === "files"
    ? {
        target: { ...entry.target, viewId: "files" },
        presentation: entry.presentation,
        entryId: entry.id,
      }
    : undefined;
}

function latestFilesEntry(
  navigation: PaneNavigation,
  target?: ViewTarget,
): NavigationEntry | undefined {
  return navigation.entries
    .slice(0, navigation.cursor + 1)
    .reverse()
    .find(
      (entry) =>
        entry.target.kind === "view" &&
        entry.target.viewId === "files" &&
        (!target || sameTarget(entry.target, target)),
    );
}

function normalizePane(pane: Pane): Pane {
  let lastFiles = pane.lastFiles;
  if (!lastFiles?.entryId) {
    const latest = latestFilesEntry(pane.navigation, lastFiles?.target);
    if (latest)
      lastFiles = lastFiles
        ? { ...lastFiles, entryId: latest.id }
        : filesState(latest);
  }
  const navigation = normalizeNavigation(pane.navigation);
  return navigation === pane.navigation && lastFiles === pane.lastFiles
    ? pane
    : { ...pane, navigation, ...(lastFiles ? { lastFiles } : {}) };
}

export function normalizeLayout(state: LayoutState): LayoutState {
  const normalizeTab = (tab: TopicTab): TopicTab => {
    const panes = tab.panes.map(normalizePane);
    return panes.every((pane, index) => pane === tab.panes[index])
      ? tab
      : { ...tab, panes };
  };
  return {
    ...state,
    tabs: state.tabs.map(normalizeTab),
    closedTabs: state.closedTabs.slice(-MAX_CLOSED_TABS).map((closed) => ({
      ...closed,
      tab: normalizeTab(closed.tab),
    })),
  };
}

function navigatePane(pane: Pane, navigation: PaneNavigation): Pane {
  const retained = normalizePane(pane);
  const lastFiles = filesState(currentEntry(navigation)) ?? retained.lastFiles;
  return { ...retained, navigation, ...(lastFiles ? { lastFiles } : {}) };
}

export interface TopicTab {
  readonly id: string;
  readonly name: string;
  readonly layout: LayoutNode;
  readonly panes: readonly Pane[];
  readonly activePaneId: string;
  readonly maximizedPaneId: string | null;
  readonly conversationIds: readonly string[];
}

export interface LayoutState {
  readonly tabs: readonly TopicTab[];
  readonly activeTabId: string | null;
  readonly closedTabs: readonly {
    readonly tab: TopicTab;
    readonly index: number;
  }[];
}

export interface PaneAddress {
  readonly tabId: string;
  readonly paneId: string;
}

export type LayoutIntent =
  | {
      readonly type: "new-tab";
      readonly target?: ViewTarget;
      readonly presentation?: PresentationValue;
    }
  | { readonly type: "select-tab"; readonly tabId: string }
  | {
      readonly type: "rename-tab";
      readonly tabId: string;
      readonly name: string;
    }
  | {
      readonly type: "reorder-tab";
      readonly tabId: string;
      readonly targetTabId: string;
      readonly position: "before" | "after";
    }
  | { readonly type: "close-tab"; readonly tabId: string }
  | { readonly type: "close-all-tabs" }
  | { readonly type: "close-other-tabs"; readonly tabId: string }
  | { readonly type: "reopen-tab" }
  | ({ readonly type: "select-pane" } & PaneAddress)
  | {
      readonly type: "open";
      readonly target: ViewTarget;
      readonly destination?: PaneAddress;
      readonly revealExisting?: false;
    }
  | ({ readonly type: "history"; readonly delta: -1 | 1 } & PaneAddress)
  | ({
      readonly type: "retain-presentation";
      readonly entryId: string;
      readonly presentation: PresentationValue;
    } & PaneAddress)
  | ({
      readonly type: "split";
      readonly edge: PaneEdge;
      readonly target?: ViewTarget;
    } & PaneAddress)
  | ({
      readonly type: "move";
      readonly targetPaneId: string;
      readonly edge: PaneEdge;
    } & PaneAddress)
  | {
      readonly type: "resize";
      readonly tabId: string;
      readonly splitId: string;
      readonly ratio: number;
    }
  | ({ readonly type: "maximize" } & PaneAddress)
  | ({ readonly type: "close-pane" } & PaneAddress);

export function hasTemporaryChat(
  layout: LayoutState,
  conversationId: string,
): boolean {
  const tabs = [...layout.tabs, ...layout.closedTabs.map(({ tab }) => tab)];
  return tabs.some((tab) =>
    tab.panes.some((pane) =>
      pane.navigation.entries.some(
        ({ target }) =>
          target.kind === "new-conversation" &&
          target.conversationId === conversationId,
      ),
    ),
  );
}

export function removeConversations(
  state: LayoutState,
  deleted: ReadonlySet<string>,
  nextId: () => string,
): LayoutState {
  if (!deleted.size) return state;
  function cleanTab(tab: TopicTab): TopicTab {
    const conversationIds = tab.conversationIds.filter(
      (id) => !deleted.has(id),
    );
    const panes = tab.panes.map((pane) => {
      const { entries, cursor } = pane.navigation;
      const retained: NavigationEntry[] = [];
      let preceding = -1;
      for (const [index, item] of entries.entries()) {
        const { target } = item;
        if (
          (target.kind === "conversation" ||
            target.kind === "new-conversation") &&
          deleted.has(target.conversationId)
        )
          continue;
        retained.push(item);
        if (index <= cursor) preceding = retained.length - 1;
      }
      if (retained.length === entries.length) return pane;
      if (!retained.length) retained.push(entry({ kind: "empty" }, nextId));
      return navigatePane(pane, {
        entries: retained,
        cursor: Math.max(0, preceding),
      });
    });
    return conversationIds.length === tab.conversationIds.length &&
      panes.every((pane, index) => pane === tab.panes[index])
      ? tab
      : { ...tab, panes, conversationIds };
  }
  const tabs = state.tabs.map(cleanTab);
  const closedTabs = state.closedTabs.map((closed) => {
    const tab = cleanTab(closed.tab);
    return tab === closed.tab ? closed : { ...closed, tab };
  });
  return tabs.every((tab, index) => tab === state.tabs[index]) &&
    closedTabs.every((closed, index) => closed === state.closedTabs[index])
    ? state
    : { ...state, tabs, closedTabs };
}

export function emptyLayout(): LayoutState {
  return { tabs: [], activeTabId: null, closedTabs: [] };
}

export function selectedTab(state: LayoutState): TopicTab | undefined {
  return state.tabs.find((tab) => tab.id === state.activeTabId);
}

export function tabTitle(
  tab: TopicTab,
  titleFor: (target: ViewTarget) => string,
): string {
  const first = paneOrder(tab.layout)[0];
  const pane = tab.panes.find((item) => item.id === first)!;
  return tab.name || titleFor(currentEntry(pane.navigation).target);
}

export function tabHasActivity(
  tab: TopicTab,
  isRunning: (conversationId: string) => boolean,
): boolean {
  return tab.panes.some((pane) => {
    const target = currentEntry(pane.navigation).target;
    return target.kind === "conversation" && isRunning(target.conversationId);
  });
}

function updateTab(
  state: LayoutState,
  tabId: string,
  update: (tab: TopicTab) => TopicTab,
): LayoutState {
  const previous = state.tabs.find((tab) => tab.id === tabId);
  if (!previous) return state;
  const next = update(previous);
  return next === previous
    ? state
    : {
        ...state,
        tabs: state.tabs.map((tab) => (tab === previous ? next : tab)),
      };
}

function updatePane(tab: TopicTab, pane: Pane): TopicTab {
  return {
    ...tab,
    panes: tab.panes.map((item) => (item.id === pane.id ? pane : item)),
  };
}

function associateConversation(tab: TopicTab, target: ViewTarget): TopicTab {
  if (
    target.kind !== "conversation" ||
    tab.conversationIds.includes(target.conversationId)
  )
    return tab;
  return {
    ...tab,
    conversationIds: [...tab.conversationIds, target.conversationId],
  };
}

function focusPane(tab: TopicTab, paneId: string): TopicTab {
  if (tab.activePaneId === paneId) return tab;
  return {
    ...tab,
    activePaneId: paneId,
    maximizedPaneId: tab.maximizedPaneId ? paneId : null,
  };
}

function activate(state: LayoutState, address: PaneAddress): LayoutState {
  const tab = state.tabs.find((item) => item.id === address.tabId);
  if (!tab?.panes.some((pane) => pane.id === address.paneId)) return state;
  const focused = updateTab(state, tab.id, (item) =>
    focusPane(item, address.paneId),
  );
  return focused.activeTabId === tab.id
    ? focused
    : { ...focused, activeTabId: tab.id };
}

function openConversation(
  state: LayoutState,
  conversationId: string,
): PaneAddress | undefined {
  const active = selectedTab(state);
  const tabs = active
    ? [active, ...state.tabs.filter((tab) => tab !== active)]
    : state.tabs;
  for (const tab of tabs) {
    const order = paneOrder(tab.layout);
    const panes =
      tab === active
        ? [tab.activePaneId, ...order.filter((id) => id !== tab.activePaneId)]
        : order;
    for (const paneId of panes) {
      const pane = tab.panes.find((item) => item.id === paneId)!;
      const target = currentEntry(pane.navigation).target;
      if (
        target.kind === "conversation" &&
        target.conversationId === conversationId
      )
        return { tabId: tab.id, paneId };
    }
  }
  return undefined;
}

function entry(target: ViewTarget, nextId: () => string): NavigationEntry {
  return { id: nextId(), target, presentation: null };
}

function createPane(
  target: ViewTarget,
  nextId: () => string,
  presentation: PresentationValue = null,
): Pane {
  return {
    id: nextId(),
    navigation: {
      entries: [{ ...entry(target, nextId), presentation }],
      cursor: 0,
    },
  };
}

function addTab(
  state: LayoutState,
  target: ViewTarget,
  nextId: () => string,
  presentation?: PresentationValue,
): LayoutState {
  if (state.tabs.length >= MAX_OPEN_TABS) return state;
  const id = nextId();
  const pane = createPane(target, nextId, presentation);
  const tab: TopicTab = {
    id,
    name: "",
    layout: { kind: "pane", id: pane.id },
    panes: [pane],
    activePaneId: pane.id,
    maximizedPaneId: null,
    conversationIds:
      target.kind === "conversation" ? [target.conversationId] : [],
  };
  return { ...state, tabs: [...state.tabs, tab], activeTabId: id };
}

export function layoutLimit(
  state: LayoutState,
  intent: LayoutIntent,
): "tabs" | "panes" | undefined {
  if (
    (intent.type === "new-tab" ||
      (intent.type === "reopen-tab" && state.closedTabs.length > 0)) &&
    state.tabs.length >= MAX_OPEN_TABS
  )
    return "tabs";
  if (intent.type === "split") {
    const tab = state.tabs.find((tab) => tab.id === intent.tabId);
    if (
      tab &&
      tab.panes.some((pane) => pane.id === intent.paneId) &&
      tab.panes.length >= MAX_PANES_PER_TAB
    )
      return "panes";
  }
}

/**
 * The owner supplies fresh IDs and cancels effects on closure, even if a tab is reopened.
 * This reducer checks address existence, not the lifetime of asynchronous callers.
 */
export function reduceLayout(
  state: LayoutState,
  intent: LayoutIntent,
  nextId: () => string,
): LayoutState {
  if (
    state.closedTabs.length > MAX_CLOSED_TABS ||
    [...state.tabs, ...state.closedTabs.map((closed) => closed.tab)].some(
      (tab) =>
        tab.panes.some(
          (pane) => pane.navigation.entries.length > MAX_NAVIGATION_ENTRIES,
        ),
    )
  )
    state = normalizeLayout(state);
  if (layoutLimit(state, intent)) return state;
  switch (intent.type) {
    case "new-tab":
      return addTab(
        state,
        intent.target ?? { kind: "empty" },
        nextId,
        intent.presentation,
      );
    case "select-tab":
      return state.tabs.some((tab) => tab.id === intent.tabId) &&
        state.activeTabId !== intent.tabId
        ? { ...state, activeTabId: intent.tabId }
        : state;
    case "rename-tab":
      return updateTab(state, intent.tabId, (tab) =>
        tab.name === intent.name.trim()
          ? tab
          : { ...tab, name: intent.name.trim() },
      );
    case "reorder-tab": {
      const from = state.tabs.findIndex((tab) => tab.id === intent.tabId);
      const target = state.tabs.findIndex(
        (tab) => tab.id === intent.targetTabId,
      );
      if (from < 0 || target < 0 || from === target) return state;
      const to =
        target +
        (intent.position === "after" ? 1 : 0) -
        (from < target ? 1 : 0);
      if (from === to) return state;
      const tabs = [...state.tabs];
      tabs.splice(from, 1);
      tabs.splice(to, 0, state.tabs[from]!);
      return { ...state, tabs };
    }
    case "close-tab": {
      const index = state.tabs.findIndex((tab) => tab.id === intent.tabId);
      const tab = state.tabs[index];
      if (!tab) return state;
      const tabs = state.tabs.filter((item) => item !== tab);
      const closed: LayoutState = {
        ...state,
        tabs,
        activeTabId:
          state.activeTabId === tab.id
            ? (tabs[Math.min(index, tabs.length - 1)]?.id ?? null)
            : state.activeTabId,
        closedTabs: [...state.closedTabs, { tab, index }].slice(
          -MAX_CLOSED_TABS,
        ),
      };
      return tabs.length ? closed : addTab(closed, { kind: "empty" }, nextId);
    }
    case "close-all-tabs":
    case "close-other-tabs": {
      if (intent.type === "close-all-tabs" && !state.tabs.length)
        return addTab(state, { kind: "empty" }, nextId);
      const keep = intent.type === "close-other-tabs" ? intent.tabId : null;
      if (keep !== null && !state.tabs.some((tab) => tab.id === keep))
        return state;
      return [...state.tabs]
        .reverse()
        .reduce(
          (remaining, tab) =>
            tab.id === keep
              ? remaining
              : reduceLayout(
                  remaining,
                  { type: "close-tab", tabId: tab.id },
                  nextId,
                ),
          state,
        );
    }
    case "reopen-tab": {
      const closed = state.closedTabs.at(-1);
      if (!closed) return state;
      const tabs = [...state.tabs];
      tabs.splice(closed.index, 0, closed.tab);
      return {
        ...state,
        tabs,
        activeTabId: closed.tab.id,
        closedTabs: state.closedTabs.slice(0, -1),
      };
    }
    case "select-pane":
      return activate(state, intent);
    case "open": {
      if (
        intent.destination &&
        !state.tabs.some(
          (tab) =>
            tab.id === intent.destination!.tabId &&
            tab.panes.some((pane) => pane.id === intent.destination!.paneId),
        )
      )
        return state;
      if (
        intent.target.kind === "conversation" &&
        intent.revealExisting !== false
      ) {
        const found = openConversation(state, intent.target.conversationId);
        if (found) return activate(state, found);
      }
      const tab = intent.destination
        ? state.tabs.find((item) => item.id === intent.destination!.tabId)
        : selectedTab(state);
      if (!tab) return addTab(state, intent.target, nextId);
      const paneId = intent.destination?.paneId ?? tab.activePaneId;
      const pane = tab.panes.find((item) => item.id === paneId)!;
      const current = currentEntry(pane.navigation);
      const genericFiles =
        intent.target.kind === "view" &&
        intent.target.viewId === "files" &&
        intent.target.contentId === undefined;
      const remembered = normalizePane(pane).lastFiles;
      const target = genericFiles
        ? (filesState(current)?.target ?? remembered?.target ?? intent.target)
        : intent.target;
      const opened = sameTarget(current.target, target)
        ? state
        : updateTab(state, tab.id, (item) =>
            associateConversation(
              updatePane(
                item,
                navigatePane(
                  pane,
                  visit(pane.navigation, {
                    ...entry(target, nextId),
                    presentation: genericFiles
                      ? (remembered?.presentation ?? null)
                      : null,
                  }),
                ),
              ),
              target,
            ),
          );
      return activate(opened, { tabId: tab.id, paneId });
    }
    case "split": {
      const { tabId, paneId, edge, target = { kind: "empty" } } = intent;
      const split = updateTab(state, tabId, (tab) => {
        if (!tab.panes.some(({ id }) => id === paneId)) return tab;
        const added = createPane(target, nextId);
        return associateConversation(
          {
            ...tab,
            layout: insertPane(tab.layout, paneId, added.id, edge, nextId()),
            panes: [...tab.panes, added],
            activePaneId: added.id,
            maximizedPaneId: null,
          },
          target,
        );
      });
      return split !== state && intent.target
        ? { ...split, activeTabId: tabId }
        : split;
    }
    case "resize":
      return updateTab(state, intent.tabId, (tab) => {
        const layout = resizeSplit(tab.layout, intent.splitId, intent.ratio);
        return layout === tab.layout ? tab : { ...tab, layout };
      });
    default:
      return updateTab(state, intent.tabId, (tab) => {
        const pane = tab.panes.find((item) => item.id === intent.paneId);
        if (!pane) return tab;
        switch (intent.type) {
          case "history": {
            const navigation = traverse(pane.navigation, intent.delta);
            return navigation === pane.navigation
              ? tab
              : associateConversation(
                  updatePane(tab, navigatePane(pane, navigation)),
                  currentEntry(navigation).target,
                );
          }
          case "retain-presentation": {
            const navigation = retainPresentation(
              pane.navigation,
              intent.entryId,
              intent.presentation,
            );
            const retained = normalizePane(pane);
            const lastFiles =
              retained.lastFiles?.entryId === intent.entryId
                ? { ...retained.lastFiles, presentation: intent.presentation }
                : retained.lastFiles;
            return navigation === pane.navigation &&
              lastFiles === retained.lastFiles
              ? tab
              : updatePane(tab, {
                  ...retained,
                  navigation,
                  ...(lastFiles ? { lastFiles } : {}),
                });
          }
          case "move": {
            if (
              pane.id === intent.targetPaneId ||
              !tab.panes.some((item) => item.id === intent.targetPaneId)
            )
              return tab;
            const remaining = removePane(tab.layout, pane.id)!;
            return {
              ...tab,
              layout: insertPane(
                remaining,
                intent.targetPaneId,
                pane.id,
                intent.edge,
                nextId(),
              ),
              activePaneId: pane.id,
              maximizedPaneId: null,
            };
          }
          case "maximize":
            return {
              ...tab,
              activePaneId: pane.id,
              maximizedPaneId: tab.maximizedPaneId === pane.id ? null : pane.id,
            };
          case "close-pane": {
            const layout = removePane(tab.layout, pane.id);
            if (!layout) {
              const empty = createPane({ kind: "empty" }, nextId);
              return {
                ...tab,
                layout: { kind: "pane", id: empty.id },
                panes: [empty],
                activePaneId: empty.id,
                maximizedPaneId: null,
              };
            }
            const activePaneId =
              tab.activePaneId === pane.id
                ? paneOrder(layout)[0]!
                : tab.activePaneId;
            return {
              ...tab,
              layout,
              panes: tab.panes.filter((item) => item !== pane),
              activePaneId,
              maximizedPaneId:
                tab.maximizedPaneId === pane.id ? null : tab.maximizedPaneId,
            };
          }
        }
      });
  }
}
