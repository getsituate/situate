import { t } from "@situate/localization";
import type { ShortcutHint } from "@situate/ui";
import defaults from "../../../contracts/keyboard-shortcuts.json";
import type { LayoutAction } from "./actions";
import type { ShortcutPlatform } from "./shortcut-keys";

export type ShortcutAction =
  | LayoutAction
  | { readonly type: "new-chat" }
  | { readonly type: "start-dictation" }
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
  entries: readonly (readonly [
    BuiltinActionId,
    BuiltinShortcut["title"],
    ShortcutAction,
  ])[],
): BuiltinShortcut[] {
  return entries.map(([id, title, action]) => ({
    id,
    title,
    group,
    action,
    defaults: defaults[id],
  }));
}

export const builtinShortcuts: readonly BuiltinShortcut[] = [
  ...shortcutGroup("tabs", [
    [
      "layout.new-tab",
      () => t("shortcuts.actions.newTab"),
      { type: "create-tab" },
    ],
    ["layout.close-tab", () => t("layoutUi.closeTab"), { type: "close-tab" }],
    [
      "layout.rename-tab",
      () => t("layoutUi.rename"),
      { type: "prompt-tab-name" },
    ],
    [
      "layout.close-other-tabs",
      () => t("layoutUi.closeOtherTabs"),
      { type: "close-other-tabs" },
    ],
    [
      "layout.close-all-tabs",
      () => t("layoutUi.closeAllTabs"),
      { type: "close-all-tabs" },
    ],
    [
      "layout.reopen-tab",
      () => t("layoutUi.reopenTab"),
      { type: "reopen-tab" },
    ],
    [
      "layout.next-tab",
      () => t("shortcuts.actions.nextTab"),
      { type: "cycle-tab", delta: 1 },
    ],
    [
      "layout.previous-tab",
      () => t("shortcuts.actions.previousTab"),
      { type: "cycle-tab", delta: -1 },
    ],
    [
      "layout.move-tab-left",
      () => t("shortcuts.actions.moveTabLeft"),
      { type: "move-active-tab", delta: -1 },
    ],
    [
      "layout.move-tab-right",
      () => t("shortcuts.actions.moveTabRight"),
      { type: "move-active-tab", delta: 1 },
    ],
  ]),
  ...shortcutGroup("panes", [
    [
      "layout.split-left",
      () => t("shortcuts.actions.splitLeft"),
      { type: "split-pane", edge: "left" },
    ],
    [
      "layout.split-right",
      () => t("shortcuts.actions.splitRight"),
      { type: "split-pane", edge: "right" },
    ],
    [
      "layout.split-up",
      () => t("shortcuts.actions.splitUp"),
      { type: "split-pane", edge: "top" },
    ],
    [
      "layout.split-down",
      () => t("shortcuts.actions.splitDown"),
      { type: "split-pane", edge: "bottom" },
    ],
    [
      "layout.close-pane",
      () => t("shortcuts.actions.closeActiveView"),
      { type: "close-active-view" },
    ],
    [
      "layout.close-only-pane",
      () => t("layoutUi.closePane"),
      { type: "close-pane" },
    ],
    [
      "layout.history-back",
      () => t("layoutUi.back"),
      { type: "history", delta: -1 },
    ],
    [
      "layout.history-forward",
      () => t("layoutUi.forward"),
      { type: "history", delta: 1 },
    ],
    [
      "layout.maximize-pane",
      () => t("shortcuts.actions.toggleMaximizePane"),
      { type: "maximize" },
    ],
    [
      "layout.focus-left",
      () => t("shortcuts.actions.focusLeft"),
      { type: "focus-pane", direction: "left" },
    ],
    [
      "layout.focus-right",
      () => t("shortcuts.actions.focusRight"),
      { type: "focus-pane", direction: "right" },
    ],
    [
      "layout.focus-up",
      () => t("shortcuts.actions.focusUp"),
      { type: "focus-pane", direction: "top" },
    ],
    [
      "layout.focus-down",
      () => t("shortcuts.actions.focusDown"),
      { type: "focus-pane", direction: "bottom" },
    ],
  ]),
  ...shortcutGroup("chat", [
    ["chat.new", () => t("navigation.newChat"), { type: "new-chat" }],
    [
      "chat.start-dictation",
      () => t("dictation.record"),
      { type: "start-dictation" },
    ],
  ]),
  ...shortcutGroup("navigation", [
    [
      "navigation.files",
      () => t("navigation.files"),
      { type: "open-view", viewId: "files" },
    ],
    [
      "navigation.documents",
      () => t("documents.title"),
      { type: "open-view", viewId: "documents" },
    ],
    [
      "navigation.settings",
      () => t("navigation.settings"),
      { type: "open-view", viewId: "settings" },
    ],
    [
      "navigation.plugins",
      () => t("navigation.plugins"),
      { type: "open-view", viewId: "plugins" },
    ],
  ]),
];

export function viewActionId(viewId: string): BuiltinActionId | undefined {
  return builtinShortcuts.find(
    ({ action }) => action.type === "open-view" && action.viewId === viewId,
  )?.id;
}
