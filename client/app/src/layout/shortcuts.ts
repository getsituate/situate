import { t, type MessageKey } from "@situate/localization";
import type { ShortcutHint } from "@situate/ui";
import defaults from "../../../contracts/keyboard-shortcuts.json";
import type { LayoutAction } from "./actions";
import type { ShortcutPlatform } from "./shortcut-keys";

export type ShortcutAction =
  | LayoutAction
  | { readonly type: "new-chat" }
  | { readonly type: "prompt-tab-name" }
  | {
      readonly type: "open-view";
      readonly viewId: "files" | "documents" | "settings" | "plugins";
    };

type BuiltinShortcut = {
  readonly id: keyof typeof defaults;
  readonly title: () => string;
  readonly group: "tabs" | "panes" | "chat" | "navigation";
  readonly action: ShortcutAction;
  readonly defaults: Readonly<Partial<Record<ShortcutPlatform, string>>>;
};

export type BuiltinActionId = BuiltinShortcut["id"];
export type ShortcutLookup = (id: BuiltinActionId) => ShortcutHint | undefined;

function shortcutGroup(
  group: BuiltinShortcut["group"],
  entries: readonly (readonly [BuiltinActionId, MessageKey, ShortcutAction])[],
): BuiltinShortcut[] {
  return entries.map(([id, title, action]) => ({
    id,
    title: () => t(title),
    group,
    action,
    defaults: defaults[id],
  }));
}

export const builtinShortcuts: readonly BuiltinShortcut[] = [
  ...shortcutGroup("tabs", [
    ["layout.new-tab", "shortcuts.actions.newTab", { type: "create-tab" }],
    ["layout.close-tab", "layoutUi.closeTab", { type: "close-tab" }],
    ["layout.rename-tab", "layoutUi.rename", { type: "prompt-tab-name" }],
    [
      "layout.close-other-tabs",
      "layoutUi.closeOtherTabs",
      { type: "close-other-tabs" },
    ],
    [
      "layout.close-all-tabs",
      "layoutUi.closeAllTabs",
      { type: "close-all-tabs" },
    ],
    ["layout.reopen-tab", "layoutUi.reopenTab", { type: "reopen-tab" }],
    [
      "layout.next-tab",
      "shortcuts.actions.nextTab",
      { type: "cycle-tab", delta: 1 },
    ],
    [
      "layout.previous-tab",
      "shortcuts.actions.previousTab",
      { type: "cycle-tab", delta: -1 },
    ],
    [
      "layout.move-tab-left",
      "shortcuts.actions.moveTabLeft",
      { type: "move-active-tab", delta: -1 },
    ],
    [
      "layout.move-tab-right",
      "shortcuts.actions.moveTabRight",
      { type: "move-active-tab", delta: 1 },
    ],
  ]),
  ...shortcutGroup("panes", [
    [
      "layout.split-left",
      "shortcuts.actions.splitLeft",
      { type: "split-pane", edge: "left" },
    ],
    [
      "layout.split-right",
      "shortcuts.actions.splitRight",
      { type: "split-pane", edge: "right" },
    ],
    [
      "layout.split-up",
      "shortcuts.actions.splitUp",
      { type: "split-pane", edge: "top" },
    ],
    [
      "layout.split-down",
      "shortcuts.actions.splitDown",
      { type: "split-pane", edge: "bottom" },
    ],
    [
      "layout.close-pane",
      "shortcuts.actions.closeActiveView",
      { type: "close-active-view" },
    ],
    ["layout.close-only-pane", "layoutUi.closePane", { type: "close-pane" }],
    ["layout.history-back", "layoutUi.back", { type: "history", delta: -1 }],
    [
      "layout.history-forward",
      "layoutUi.forward",
      { type: "history", delta: 1 },
    ],
    [
      "layout.maximize-pane",
      "shortcuts.actions.toggleMaximizePane",
      { type: "maximize" },
    ],
    [
      "layout.focus-left",
      "shortcuts.actions.focusLeft",
      { type: "focus-pane", direction: "left" },
    ],
    [
      "layout.focus-right",
      "shortcuts.actions.focusRight",
      { type: "focus-pane", direction: "right" },
    ],
    [
      "layout.focus-up",
      "shortcuts.actions.focusUp",
      { type: "focus-pane", direction: "top" },
    ],
    [
      "layout.focus-down",
      "shortcuts.actions.focusDown",
      { type: "focus-pane", direction: "bottom" },
    ],
  ]),
  ...shortcutGroup("chat", [
    ["chat.new", "navigation.newChat", { type: "new-chat" }],
  ]),
  ...shortcutGroup("navigation", [
    [
      "navigation.files",
      "navigation.files",
      { type: "open-view", viewId: "files" },
    ],
    [
      "navigation.documents",
      "documents.title",
      { type: "open-view", viewId: "documents" },
    ],
    [
      "navigation.settings",
      "navigation.settings",
      { type: "open-view", viewId: "settings" },
    ],
    [
      "navigation.plugins",
      "navigation.plugins",
      { type: "open-view", viewId: "plugins" },
    ],
  ]),
];

export function viewActionId(viewId: string): BuiltinActionId | undefined {
  return builtinShortcuts.find(
    ({ action }) => action.type === "open-view" && action.viewId === viewId,
  )?.id;
}
