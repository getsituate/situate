import copy from "../localization/en.tabs.json" with { type: "json" };
import { createChatState, type ChatRun } from "../chat/model";
import { greetings } from "../navigation/greetings";
import { archiveTitles } from "../navigation/fixtures";
import type { SettingsPage, WorkspaceDocument } from "../settings/model";
import {
  chatGuard,
  choiceGuard,
  resolvedModelId,
  cloneAiState,
  currentWorkspace,
  type AiState,
} from "../ai/model";
import {
  validThinkingSelection,
  selectedThinking,
  thinkingKey,
  type ThinkingChoices,
  type ThinkingSelection,
} from "../chat/thinking";

export type PinnedView =
  | "day"
  | "calendar"
  | "tasks"
  | "notes"
  | "reading"
  | "documents"
  | "review"
  | "files"
  | "activity";
export type View =
  "empty" | "note" | "chat" | "views" | "settings" | PinnedView;
export type SettingsTarget =
  | "settings"
  | `settings:${SettingsPage}`
  | `settings:synchronization/account/${string}`
  | "settings:synchronization/conflicts";
export type ViewTarget = View | `conversation:${string}` | SettingsTarget;
export interface Conversation {
  id: string;
  title: string;
  draft: string;
  workspaceReference?: WorkspaceDocument;
  activity: "working" | "ready";
  replies?: Record<number, string>;
  unread?: boolean;
  pendingReply?: string;
  tabIds: string[];
  messages: string[];
  archived: boolean;
  greeting: string;
  ai: AiState;
  thinking: ThinkingChoices;
  run: ChatRun | null;
}
function conversationPresentation(index = 0) {
  const { ai, thinking } = createChatState("chat-complete");
  return {
    ai,
    thinking,
    run: null,
    greeting: greetings[index % greetings.length]!,
  };
}
function setActivity(
  conversation: Conversation,
  value: Conversation["activity"],
) {
  if (
    value === "working" &&
    (conversation.activity === "working" || chatGuard(conversation.ai))
  )
    return;
  conversation.run =
    value === "working"
      ? {
          connection:
            currentWorkspace(conversation.ai).connection?.id ??
            currentWorkspace(conversation.ai).connection?.provider ??
            null,
          model: resolvedModelId(conversation.ai),
          thinking: selectedThinking(conversation.ai, conversation.thinking),
        }
      : null;
  conversation.activity = value;
  currentWorkspace(conversation.ai).response =
    value === "working" ? "streaming" : "idle";
}
export type Edge = "left" | "right" | "top" | "bottom";
export type Availability = "ready" | "loading" | "unavailable";
export interface Pane {
  id: string;
  history: ViewTarget[];
  cursor: number;
  availability: Availability;
}
export type Layout =
  | { kind: "pane"; id: string }
  | {
      kind: "split";
      id: string;
      axis: "row" | "column";
      ratio: number;
      first: Layout;
      second: Layout;
    };
export interface TopicTab {
  id: string;
  name: string;
  layout: Layout;
  panes: Record<string, Pane>;
  active: string;
  maximized: string | null;
}
export type ReplyMarker = "bend" | "dot";
export interface TabsState {
  replyMarker?: ReplyMarker;
  tabs: TopicTab[];
  closedTabs: TopicTab[];
  active: string;
  next: number;
  pinnedViews: PinnedView[];
  conversations: Record<string, Conversation>;
  conversationsLoading: boolean;
  archiveLimit?: number;
  completed: number[];
  dashboardCompleted: boolean[];
}
export type TabsAction =
  | { type: "reply-marker"; value: ReplyMarker }
  | { type: "finish-reply"; id: string }
  | { type: "read-reply"; id: string; index: number }
  | { type: "new-tab" }
  | { type: "reopen-tab" }
  | { type: "select-tab"; id: string }
  | { type: "rename-tab"; id: string; name: string }
  | { type: "close-tab"; id: string }
  | { type: "close-other-tabs"; id: string }
  | { type: "close-all-tabs" }
  | { type: "select-pane"; id: string }
  | { type: "open"; id: string; view: ViewTarget }
  | { type: "navigate"; view: ViewTarget }
  | { type: "new-conversation"; id?: string }
  | { type: "pin-view"; view: PinnedView }
  | { type: "archive-conversation"; id: string }
  | { type: "load-older-conversations" }
  | { type: "delete-conversation"; id: string }
  | { type: "rename-conversation"; id: string; title: string }
  | { type: "send"; id: string }
  | { type: "conversation-ai"; id: string; value: AiState }
  | { type: "conversation-thinking"; id: string; value: ThinkingSelection }
  | { type: "history"; id: string; delta: -1 | 1 }
  | { type: "split"; id: string; edge: Edge }
  | { type: "move"; id: string; target: string; edge: Edge }
  | { type: "resize"; id: string; ratio: number }
  | { type: "maximize"; id: string }
  | { type: "close-pane"; id: string }
  | { type: "availability"; value: Availability }
  | { type: "conversation-list-loading"; value: boolean }
  | { type: "draft"; id: string; value: string }
  | { type: "remove-workspace-reference"; id: string }
  | { type: "task"; index: number }
  | { type: "dashboard-task"; index: number }
  | { type: "activity"; id: string; value: Conversation["activity"] };

export const tabScenarios = [
  {
    id: "tabs-move-pane",
    label: "Move pane · touch controls",
    group: "Tabs and panes",
  },
  {
    id: "tabs-maximized",
    label: "Maximized pane · navigation",
    group: "Tabs and panes",
  },
  {
    id: "tabs-maximized-many",
    label: "Maximized pane · many long labels",
    group: "Tabs and panes",
  },
  {
    id: "tabs-overview",
    label: "Topic with three panes",
    group: "Tabs and panes",
  },
  {
    id: "tabs-tasks-chat",
    label: copy.tasksAndChat,
    group: "Tabs and panes",
  },
  {
    id: "tabs-single-topic",
    label: "One tab with three panes",
    group: "Tabs and panes",
  },
  {
    id: "tabs-multiple-topics",
    label: "Multiple tabs with one pane",
    group: "Tabs and panes",
  },
  { id: "tabs-unread", label: "Unread replies", group: "Tabs and panes" },
  { id: "tabs-empty", label: "New tab", group: "Tabs and panes" },
  {
    id: "tabs-archive-pagination",
    label: "Archive with older conversations",
    group: "Tabs and panes",
  },
  {
    id: "tabs-no-pins",
    label: "New tab without pinned views",
    group: "Tabs and panes",
  },
  { id: "tabs-all-pins", label: "All views pinned", group: "Tabs and panes" },
  { id: "tabs-new-chat", label: "New conversation", group: "Tabs and panes" },
  {
    id: "tabs-many",
    label: "Many tabs and long names",
    group: "Tabs and panes",
  },
  { id: "tabs-loading", label: "Pane loading", group: "Tabs and panes" },
  {
    id: "tabs-conversation-loading",
    label: "Opening conversation",
    group: "Tabs and panes",
  },
  {
    id: "tabs-conversation-list-loading",
    label: "Loading conversations in navigation",
    group: "Tabs and panes",
  },
  {
    id: "tabs-unavailable",
    label: "Unavailable view",
    group: "Tabs and panes",
  },
] as const;
export const viewNames: Record<View, string> = copy.views;
export const viewIcons = {
  empty: "plus",
  settings: "settings",
  tasks: "tasks",
  note: "notes",
  chat: "chat",
  files: "folder",
  views: "split",
  day: "calendar",
  calendar: "calendar",
  notes: "notes",
  reading: "notes",
  documents: "folder",
  review: "tasks",
  activity: "history",
} as const;
export const pinnableViews: PinnedView[] = [
  "day",
  "calendar",
  "tasks",
  "notes",
  "reading",
  "documents",
  "review",
  "files",
  "activity",
];
export const availableViews: View[] = [...pinnableViews, "note", "chat"];
export const currentTarget = (pane: Pane): ViewTarget =>
  pane.history[pane.cursor] ?? "empty";
export const currentView = (pane: Pane): View => {
  const target = currentTarget(pane);
  if (target.startsWith("conversation:")) return "chat";
  if (target.startsWith("settings:")) return "settings";
  return target as View;
};
export const conversationId = (pane: Pane): string => {
  const target = currentTarget(pane);
  return target === "chat"
    ? "garden"
    : target.startsWith("conversation:")
      ? target.slice(13)
      : "";
};
export const paneTitle = (pane: Pane, state?: TabsState): string =>
  currentTarget(pane).startsWith("conversation:")
    ? (state?.conversations[conversationId(pane)]?.title ??
      copy.newConversation)
    : viewNames[currentView(pane)];
export const hasActivity = (state: TabsState, tabId: string) =>
  Object.values(state.conversations).some(
    (item) => item.activity === "working" && item.tabIds.includes(tabId),
  );
export function tabUnread(state: TabsState, tab: TopicTab) {
  return (
    !!state.replyMarker &&
    Object.values(tab.panes).some(
      (pane) => state.conversations[conversationId(pane)]?.unread,
    )
  );
}
function visit(state: TabsState, tab: TopicTab, pane: Pane, view: ViewTarget) {
  if (
    (view === "chat" && !state.conversations.garden) ||
    (view.startsWith("conversation:") && !state.conversations[view.slice(13)])
  )
    return;
  if (currentTarget(pane) !== view) {
    pane.history = [...pane.history.slice(0, pane.cursor + 1), view];
    pane.cursor++;
  }
  pane.availability = "ready";
  tab.active = pane.id;
  if (tab.maximized) tab.maximized = pane.id;
  const conversation = state.conversations[conversationId(pane)];
  if (conversation && !conversation.tabIds.includes(tab.id))
    conversation.tabIds.push(tab.id);
}
export const activeTab = (state: TabsState) =>
  state.tabs.find((tab) => tab.id === state.active);
export function leaves(node: Layout): string[] {
  return node.kind === "pane"
    ? [node.id]
    : [...leaves(node.first), ...leaves(node.second)];
}
export function tabName(tab: TopicTab, state?: TabsState): string {
  const view = currentView(tab.panes[leaves(tab.layout)[0]!]!);
  return (
    tab.name ||
    (view === "empty"
      ? copy.newTab
      : paneTitle(tab.panes[leaves(tab.layout)[0]!]!, state))
  );
}
export function dimensions(node: Layout): { width: number; height: number } {
  if (node.kind === "pane") return { width: 280, height: 240 };
  const a = dimensions(node.first),
    b = dimensions(node.second);
  return node.axis === "row"
    ? { width: a.width + b.width + 10, height: Math.max(a.height, b.height) }
    : { width: Math.max(a.width, b.width), height: a.height + b.height + 10 };
}
function replace(node: Layout, id: string, replacement: Layout): Layout {
  if (node.id === id) return replacement;
  return node.kind === "pane"
    ? node
    : {
        ...node,
        first: replace(node.first, id, replacement),
        second: replace(node.second, id, replacement),
      };
}
function remove(node: Layout, id: string): Layout | null {
  if (node.kind === "pane") return node.id === id ? null : node;
  const first = remove(node.first, id),
    second = remove(node.second, id);
  return first && second ? { ...node, first, second } : first || second;
}
function splitAt(
  state: TabsState,
  tab: TopicTab,
  target: string,
  pane: string,
  edge: Edge,
) {
  const before = edge === "left" || edge === "top";
  const added: Layout = { kind: "pane", id: pane };
  const existing: Layout = { kind: "pane", id: target };
  tab.layout = replace(tab.layout, target, {
    kind: "split",
    id: `split-${state.next++}`,
    axis: edge === "left" || edge === "right" ? "row" : "column",
    ratio: 0.5,
    first: before ? added : existing,
    second: before ? existing : added,
  });
  tab.active = pane;
  tab.maximized = null;
}
function newPane(id: string, view: View = "empty"): Pane {
  return { id, history: [view], cursor: 0, availability: "ready" };
}
function addTab(state: TabsState, view: View = "empty", name = "") {
  const id = `tab-${state.next++}`,
    pane = `pane-${state.next++}`;
  const tab: TopicTab = {
    id,
    name,
    layout: { kind: "pane", id: pane },
    panes: { [pane]: newPane(pane, view) },
    active: pane,
    maximized: null,
  };
  state.tabs.push(tab);
  state.active = id;
  return tab;
}
export function createConversationTabs(id: string, title: string): TabsState {
  const state = createTabsState("tabs-empty");
  const tab = activeTab(state)!;
  state.conversations = {
    [id]: {
      ...conversationPresentation(),
      id,
      title,
      draft: "",
      activity: "ready",
      tabIds: [tab.id],
      messages: [],
      archived: false,
    },
  };
  tab.panes[tab.active]!.history = [`conversation:${id}`];
  return state;
}
const archivePageSize = 12;

export function createTabsState(scenario = "tabs-overview"): TabsState {
  const state: TabsState = {
    tabs: [],
    closedTabs: [],
    active: "",
    next: 1,
    pinnedViews:
      scenario === "tabs-no-pins"
        ? []
        : scenario === "tabs-all-pins"
          ? [...pinnableViews]
          : ["calendar", "tasks", "notes"],
    conversations: {
      garden: {
        ...conversationPresentation(),
        id: "garden",
        title: copy.views.chat,
        draft: "",
        activity: "ready",
        tabIds: [],
        messages: [],
        archived: false,
      },
    },
    conversationsLoading: scenario === "tabs-conversation-list-loading",
    completed: [],
    dashboardCompleted: [false, false, false],
  };
  if (scenario === "tabs-unread") {
    state.replyMarker = "bend";
    state.conversations = {};
    for (const [index, example] of copy.replyExamples.entries()) {
      const chat: Conversation = {
        ...conversationPresentation(index),
        id: example.id,
        title: example.title,
        draft: "",
        tabIds: [],
        archived: false,
        activity: "ready",
        messages: [example.prompt],
        replies: {},
        unread: example.state === "unread",
      };
      if (example.state === "working") {
        chat.pendingReply = example.reply;
        setActivity(chat, "working");
      } else chat.replies = { 0: example.reply };
      state.conversations[chat.id] = chat;
      if (index < 4) {
        const tab = addTab(state);
        visit(state, tab, tab.panes[tab.active]!, `conversation:${chat.id}`);
      }
    }
    state.active = state.tabs[0]!.id;
    return state;
  }
  if (scenario === "tabs-archive-pagination") {
    state.archiveLimit = archivePageSize;
    for (const [index, title] of archiveTitles.entries()) {
      const id = `archived-${index + 1}`;
      state.conversations[id] = {
        ...conversationPresentation(),
        id,
        title,
        draft: "",
        activity: "ready",
        tabIds: [],
        messages: [],
        archived: true,
      };
    }
    addTab(state, "empty");
    return state;
  }
  if (scenario === "tabs-conversation-loading" || state.conversationsLoading) {
    const tab = addTab(state, "note", copy.weekendConversation.title);
    const pane = tab.panes[tab.active]!;
    state.conversations.planting = {
      ...conversationPresentation(),
      id: "planting",
      title: copy.weekendConversation.title,
      draft: copy.weekendConversation.draft,
      activity: "ready",
      tabIds: [],
      messages: [copy.weekendConversation.message],
      archived: false,
    };
    visit(state, tab, pane, "conversation:planting");
    pane.availability = state.conversationsLoading ? "ready" : "loading";
    return state;
  }
  if (scenario.startsWith("plugins-activity")) {
    addTab(state, "tasks");
    addTab(state, "files");
    addTab(state, "activity");
    return state;
  }
  if (scenario === "tabs-tasks-chat") {
    const garden = addTab(state, "tasks", copy.gardenTab);
    const chat = `pane-${state.next++}`;
    garden.panes[chat] = newPane(chat, "chat");
    splitAt(state, garden, garden.active, chat, "right");
    state.conversations.garden!.tabIds = [garden.id];
    addTab(state, "day");
    addTab(state, "files");
    state.active = garden.id;
    return state;
  }
  const empty = ["tabs-empty", "tabs-no-pins", "tabs-new-chat"].includes(
    scenario,
  );
  const tab = addTab(
    state,
    empty ? "empty" : "note",
    empty ? "" : copy.gardenTab,
  );
  if (empty)
    return scenario === "tabs-new-chat"
      ? reduceTabs(state, { type: "new-conversation" })
      : state;
  state.conversations.garden!.tabIds = [tab.id];
  const note = tab.active;
  const chat = `pane-${state.next++}`;
  tab.panes[chat] = newPane(chat, "chat");
  splitAt(state, tab, note, chat, "right");
  if (tab.layout.kind === "split") tab.layout.ratio = 0.58;
  const tasks = `pane-${state.next++}`;
  tab.panes[tasks] = newPane(tasks, "tasks");
  splitAt(state, tab, note, tasks, "bottom");
  tab.active = note;
  if (tab.layout.kind === "split" && tab.layout.first.kind === "split")
    tab.layout.first.ratio = 0.56;
  if (scenario === "tabs-maximized-many") {
    for (let index = 0; index < 9; index++) {
      const id = `pane-${state.next++}`;
      const conversation = `study-${index}`;
      state.conversations[conversation] = {
        ...conversationPresentation(),
        id: conversation,
        title: copy.longPaneTitle.replace("{number}", String(index + 1)),
        draft: "",
        activity: "ready",
        tabIds: [tab.id],
        messages: [],
        archived: false,
      };
      tab.panes[id] = {
        ...newPane(id),
        history: ["note", `conversation:${conversation}`],
        cursor: 1,
      };
      splitAt(state, tab, chat, id, "bottom");
    }
    tab.maximized = tab.active;
  } else if (scenario === "tabs-maximized") {
    tab.active = chat;
    tab.maximized = chat;
    tab.panes[chat]!.history = ["note", "chat"];
    tab.panes[chat]!.cursor = 1;
  }
  if (scenario === "tabs-single-topic") return state;
  const week = addTab(state, "tasks", "My week");
  addTab(state, "files");
  if (scenario === "tabs-many")
    for (let i = 0; i < 16; i++)
      addTab(
        state,
        "note",
        `Reading and observations from the community garden · ${i + 1}`,
      );
  state.active = scenario === "tabs-multiple-topics" ? week.id : tab.id;
  if (scenario === "tabs-loading") tab.panes[note]!.availability = "loading";
  if (scenario === "tabs-unavailable")
    tab.panes[note]!.availability = "unavailable";
  return state;
}
export function reduceTabs(previous: TabsState, action: TabsAction): TabsState {
  const state: TabsState = JSON.parse(JSON.stringify(previous));
  const tab = activeTab(state);
  switch (action.type) {
    case "reply-marker":
      if (state.replyMarker) state.replyMarker = action.value;
      break;
    case "finish-reply": {
      const chat = state.conversations[action.id];
      if (!chat?.pendingReply || chat.activity !== "working") break;
      chat.replies ??= {};
      chat.replies[chat.messages.length - 1] = chat.pendingReply;
      delete chat.pendingReply;
      setActivity(chat, "ready");
      chat.unread = true;
      break;
    }
    case "read-reply": {
      const chat = state.conversations[action.id];
      if (chat?.unread && action.index === chat.messages.length - 1)
        chat.unread = false;
      break;
    }
    case "new-tab":
      addTab(state);
      break;
    case "reopen-tab": {
      const reopened = state.closedTabs.pop();
      if (reopened) {
        state.tabs.push(reopened);
        state.active = reopened.id;
      }
      break;
    }
    case "select-tab":
      if (state.tabs.some((t) => t.id === action.id)) state.active = action.id;
      break;
    case "rename-tab": {
      const target = state.tabs.find((t) => t.id === action.id);
      if (target) target.name = action.name.trim();
      break;
    }
    case "close-tab": {
      const index = state.tabs.findIndex((t) => t.id === action.id);
      if (index < 0) break;
      state.closedTabs.push(...state.tabs.splice(index, 1));
      if (!state.tabs.length) addTab(state);
      else if (state.active === action.id)
        state.active =
          state.tabs[Math.min(index, state.tabs.length - 1)]?.id ?? "";
      break;
    }
    case "close-other-tabs": {
      const retained = state.tabs.find((tab) => tab.id === action.id);
      if (retained) {
        state.closedTabs.push(
          ...state.tabs.filter((tab) => tab.id !== retained.id),
        );
        state.tabs = [retained];
        state.active = retained.id;
      }
      break;
    }
    case "close-all-tabs":
      state.closedTabs.push(...state.tabs);
      state.tabs = [];
      addTab(state);
      break;
    case "pin-view":
      if (pinnableViews.includes(action.view))
        state.pinnedViews = state.pinnedViews.includes(action.view)
          ? state.pinnedViews.filter((view) => view !== action.view)
          : [...state.pinnedViews, action.view];
      break;
    case "rename-conversation": {
      const title = action.title.replace(/[\r\n\u2028\u2029]+/g, " ").trim();
      const conversation = state.conversations[action.id];
      if (conversation && title) conversation.title = title;
      break;
    }
    case "archive-conversation": {
      const conversation = state.conversations[action.id];
      if (conversation) conversation.archived = !conversation.archived;
      break;
    }
    case "delete-conversation": {
      if (!state.conversations[action.id]) break;
      delete state.conversations[action.id];
      const isDeleted = (target: ViewTarget) =>
        target === `conversation:${action.id}` ||
        (target === "chat" && action.id === "garden");
      for (const tab of [...state.tabs, ...state.closedTabs]) {
        for (const pane of Object.values(tab.panes)) {
          if (isDeleted(currentTarget(pane))) pane.availability = "ready";
          pane.history = pane.history.map((view) =>
            isDeleted(view) ? "empty" : view,
          );
        }
      }
      break;
    }
    case "draft":
      if (state.conversations[action.id])
        state.conversations[action.id]!.draft = action.value;
      break;
    case "remove-workspace-reference":
      if (state.conversations[action.id])
        delete state.conversations[action.id]!.workspaceReference;
      break;
    case "activity":
      if (state.conversations[action.id])
        setActivity(state.conversations[action.id]!, action.value);
      break;
    case "conversation-ai": {
      const conversation = state.conversations[action.id];
      if (conversation) {
        const response = currentWorkspace(conversation.ai).response;
        conversation.ai = cloneAiState(action.value);
        currentWorkspace(conversation.ai).response = response;
      }
      break;
    }
    case "conversation-thinking": {
      const conversation = state.conversations[action.id];
      if (
        !conversation ||
        choiceGuard(conversation.ai) ||
        !validThinkingSelection(conversation.ai, action.value)
      )
        break;
      const choices = conversation.thinking[conversation.ai.workspace];
      if (action.value === null) delete choices[thinkingKey(conversation.ai)];
      else choices[thinkingKey(conversation.ai)] = action.value;
      break;
    }
    case "send": {
      const conversation = state.conversations[action.id];
      if (
        conversation?.draft.trim() &&
        conversation.activity !== "working" &&
        !chatGuard(conversation.ai)
      ) {
        conversation.messages.push(conversation.draft.trim());
        conversation.draft = "";
        delete conversation.workspaceReference;
        setActivity(conversation, "working");
      }
      break;
    }
    case "new-conversation": {
      const owner = tab ?? addTab(state);
      const pane = owner.panes[action.id ?? owner.active];
      if (!pane) break;
      const id = `chat-${state.next++}`;
      state.conversations[id] = {
        ...conversationPresentation(
          Object.keys(state.conversations).length - 1,
        ),
        id,
        title: copy.newConversation,
        draft: "",
        activity: "ready",
        tabIds: [owner.id],
        messages: [],
        archived: false,
      };
      visit(state, owner, pane, `conversation:${id}`);
      break;
    }
    case "navigate": {
      if (state.replyMarker && action.view.startsWith("conversation:")) {
        for (const existing of state.tabs) {
          const pane = Object.values(existing.panes).find(
            (p) => currentTarget(p) === action.view,
          );
          if (!pane) continue;
          state.active = existing.id;
          visit(state, existing, pane, action.view);
          return state;
        }
      }
      const owner = tab ?? addTab(state);
      visit(state, owner, owner.panes[owner.active]!, action.view);
      break;
    }
    case "dashboard-task":
      if (action.index >= 0 && action.index < state.dashboardCompleted.length)
        state.dashboardCompleted[action.index] =
          !state.dashboardCompleted[action.index];
      break;
    case "task":
      state.completed = state.completed.includes(action.index)
        ? state.completed.filter((i) => i !== action.index)
        : [...state.completed, action.index];
      break;
    case "availability":
      if (tab) tab.panes[tab.active]!.availability = action.value;
      break;
    case "conversation-list-loading":
      state.conversationsLoading = action.value;
      break;
    case "load-older-conversations":
      if (state.archiveLimit !== undefined)
        state.archiveLimit += archivePageSize;
      break;
    case "select-pane":
      if (tab?.panes[action.id]) {
        tab.active = action.id;
        if (tab.maximized) tab.maximized = action.id;
      }
      break;
    case "open": {
      const pane = tab?.panes[action.id];
      if (!pane) break;
      visit(state, tab!, pane, action.view);
      break;
    }
    case "history": {
      const pane = tab?.panes[action.id];
      if (!pane) break;
      pane.cursor = Math.max(
        0,
        Math.min(pane.history.length - 1, pane.cursor + action.delta),
      );
      pane.availability = "ready";
      break;
    }
    case "split": {
      if (!tab?.panes[action.id]) break;
      const id = `pane-${state.next++}`;
      tab.panes[id] = newPane(id);
      splitAt(state, tab, action.id, id, action.edge);
      break;
    }
    case "move": {
      if (
        !tab ||
        action.id === action.target ||
        !tab.panes[action.id] ||
        !tab.panes[action.target]
      )
        break;
      tab.layout = remove(tab.layout, action.id)!;
      splitAt(state, tab, action.target, action.id, action.edge);
      break;
    }
    case "resize": {
      if (!tab || !Number.isFinite(action.ratio)) break;
      const update = (node: Layout): void => {
        if (node.kind === "pane") return;
        if (node.id === action.id)
          node.ratio = Math.min(0.9, Math.max(0.1, action.ratio));
        else {
          update(node.first);
          update(node.second);
        }
      };
      update(tab.layout);
      break;
    }
    case "maximize":
      if (tab?.panes[action.id]) {
        tab.active = action.id;
        tab.maximized = tab.maximized === action.id ? null : action.id;
      }
      break;
    case "close-pane": {
      if (!tab?.panes[action.id]) break;
      const layout = remove(tab.layout, action.id);
      if (!layout) {
        tab.panes[action.id] = newPane(action.id);
        tab.maximized = null;
        break;
      }
      tab.layout = layout;
      delete tab.panes[action.id];
      if (tab.active === action.id) tab.active = leaves(layout)[0]!;
      if (tab.maximized === action.id) tab.maximized = null;
      break;
    }
  }
  return state;
}
