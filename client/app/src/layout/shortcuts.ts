import { t } from "@situate/localization";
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

export const builtinShortcuts: readonly BuiltinShortcut[] = [
  {
    id: "layout.new-tab",
    title: () => t("shortcuts.actions.newTab"),
    group: "tabs",
    action: { type: "create-tab" },
    defaults: defaults["layout.new-tab"],
  },
  {
    id: "layout.close-tab",
    title: () => t("layoutUi.closeTab"),
    group: "tabs",
    action: { type: "close-tab" },
    defaults: defaults["layout.close-tab"],
  },
  {
    id: "layout.rename-tab",
    title: () => t("layoutUi.rename"),
    group: "tabs",
    action: { type: "prompt-tab-name" },
    defaults: defaults["layout.rename-tab"],
  },
  {
    id: "layout.close-other-tabs",
    title: () => t("layoutUi.closeOtherTabs"),
    group: "tabs",
    action: { type: "close-other-tabs" },
    defaults: defaults["layout.close-other-tabs"],
  },
  {
    id: "layout.close-all-tabs",
    title: () => t("layoutUi.closeAllTabs"),
    group: "tabs",
    action: { type: "close-all-tabs" },
    defaults: defaults["layout.close-all-tabs"],
  },
  {
    id: "layout.reopen-tab",
    title: () => t("layoutUi.reopenTab"),
    group: "tabs",
    action: { type: "reopen-tab" },
    defaults: defaults["layout.reopen-tab"],
  },
  {
    id: "layout.next-tab",
    title: () => t("shortcuts.actions.nextTab"),
    group: "tabs",
    action: { type: "cycle-tab", delta: 1 },
    defaults: defaults["layout.next-tab"],
  },
  {
    id: "layout.previous-tab",
    title: () => t("shortcuts.actions.previousTab"),
    group: "tabs",
    action: { type: "cycle-tab", delta: -1 },
    defaults: defaults["layout.previous-tab"],
  },
  {
    id: "layout.move-tab-left",
    title: () => t("shortcuts.actions.moveTabLeft"),
    group: "tabs",
    action: { type: "move-active-tab", delta: -1 },
    defaults: defaults["layout.move-tab-left"],
  },
  {
    id: "layout.move-tab-right",
    title: () => t("shortcuts.actions.moveTabRight"),
    group: "tabs",
    action: { type: "move-active-tab", delta: 1 },
    defaults: defaults["layout.move-tab-right"],
  },
  {
    id: "layout.split-left",
    title: () => t("shortcuts.actions.splitLeft"),
    group: "panes",
    action: { type: "split-pane", edge: "left" },
    defaults: defaults["layout.split-left"],
  },
  {
    id: "layout.split-right",
    title: () => t("shortcuts.actions.splitRight"),
    group: "panes",
    action: { type: "split-pane", edge: "right" },
    defaults: defaults["layout.split-right"],
  },
  {
    id: "layout.split-up",
    title: () => t("shortcuts.actions.splitUp"),
    group: "panes",
    action: { type: "split-pane", edge: "top" },
    defaults: defaults["layout.split-up"],
  },
  {
    id: "layout.split-down",
    title: () => t("shortcuts.actions.splitDown"),
    group: "panes",
    action: { type: "split-pane", edge: "bottom" },
    defaults: defaults["layout.split-down"],
  },
  {
    id: "layout.close-pane",
    title: () => t("shortcuts.actions.closeActiveView"),
    group: "panes",
    action: { type: "close-active-view" },
    defaults: defaults["layout.close-pane"],
  },
  {
    id: "layout.close-only-pane",
    title: () => t("layoutUi.closePane"),
    group: "panes",
    action: { type: "close-pane" },
    defaults: defaults["layout.close-only-pane"],
  },
  {
    id: "layout.history-back",
    title: () => t("layoutUi.back"),
    group: "panes",
    action: { type: "history", delta: -1 },
    defaults: defaults["layout.history-back"],
  },
  {
    id: "layout.history-forward",
    title: () => t("layoutUi.forward"),
    group: "panes",
    action: { type: "history", delta: 1 },
    defaults: defaults["layout.history-forward"],
  },
  {
    id: "layout.maximize-pane",
    title: () => t("shortcuts.actions.toggleMaximizePane"),
    group: "panes",
    action: { type: "maximize" },
    defaults: defaults["layout.maximize-pane"],
  },
  {
    id: "layout.focus-left",
    title: () => t("shortcuts.actions.focusLeft"),
    group: "panes",
    action: { type: "focus-pane", direction: "left" },
    defaults: defaults["layout.focus-left"],
  },
  {
    id: "layout.focus-right",
    title: () => t("shortcuts.actions.focusRight"),
    group: "panes",
    action: { type: "focus-pane", direction: "right" },
    defaults: defaults["layout.focus-right"],
  },
  {
    id: "layout.focus-up",
    title: () => t("shortcuts.actions.focusUp"),
    group: "panes",
    action: { type: "focus-pane", direction: "top" },
    defaults: defaults["layout.focus-up"],
  },
  {
    id: "layout.focus-down",
    title: () => t("shortcuts.actions.focusDown"),
    group: "panes",
    action: { type: "focus-pane", direction: "bottom" },
    defaults: defaults["layout.focus-down"],
  },
  {
    id: "chat.new",
    title: () => t("navigation.newChat"),
    group: "chat",
    action: { type: "new-chat" },
    defaults: defaults["chat.new"],
  },
  {
    id: "navigation.files",
    title: () => t("navigation.files"),
    group: "navigation",
    action: { type: "open-view", viewId: "files" },
    defaults: defaults["navigation.files"],
  },
  {
    id: "navigation.documents",
    title: () => t("documents.title"),
    group: "navigation",
    action: { type: "open-view", viewId: "documents" },
    defaults: defaults["navigation.documents"],
  },
  {
    id: "navigation.settings",
    title: () => t("navigation.settings"),
    group: "navigation",
    action: { type: "open-view", viewId: "settings" },
    defaults: defaults["navigation.settings"],
  },
  {
    id: "navigation.plugins",
    title: () => t("navigation.plugins"),
    group: "navigation",
    action: { type: "open-view", viewId: "plugins" },
    defaults: defaults["navigation.plugins"],
  },
];

export function viewActionId(viewId: string): BuiltinActionId | undefined {
  return builtinShortcuts.find(
    ({ action }) => action.type === "open-view" && action.viewId === viewId,
  )?.id;
}
