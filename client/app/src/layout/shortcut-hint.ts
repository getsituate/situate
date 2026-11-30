import { t } from "@situate/localization";
import type { ShortcutHint } from "@situate/ui";

import type { ShortcutPlatform } from "./shortcut-keys";

const modifierLabels: Readonly<Record<string, () => string>> = {
  Control: () => t("shortcuts.keys.control"),
  Alt: () => t("shortcuts.keys.alt"),
  Shift: () => t("shortcuts.keys.shift"),
  Meta: () => t("shortcuts.keys.command"),
  Space: () => t("shortcuts.keys.space"),
  ArrowLeft: () => t("shortcuts.keys.left"),
  ArrowRight: () => t("shortcuts.keys.right"),
  ArrowUp: () => t("shortcuts.keys.up"),
  ArrowDown: () => t("shortcuts.keys.down"),
};
const arrows: Readonly<Record<string, string>> = {
  ArrowLeft: "←",
  ArrowRight: "→",
  ArrowUp: "↑",
  ArrowDown: "↓",
  Plus: "+",
};
const mac: Readonly<Record<string, string>> = {
  Control: "⌃",
  Alt: "⌥",
  Shift: "⇧",
  Meta: "⌘",
};
export function displayShortcutKey(
  platform: ShortcutPlatform | undefined,
  key: string,
  visual: boolean,
) {
  if (visual)
    return (
      (platform === "macos" ? mac[key] : undefined) ??
      arrows[key] ??
      spokenKey(platform, key)
    );
  return spokenKey(platform, key);
}
function spokenKey(platform: ShortcutPlatform | undefined, key: string) {
  if (key === "Alt" && platform === "macos") return t("shortcuts.keys.option");
  const translateKey = modifierLabels[key];
  return translateKey ? translateKey() : (arrows[key] ?? key);
}

export function shortcutHint(
  platform: ShortcutPlatform,
  keys: string,
): ShortcutHint {
  return {
    keys,
    label: keys
      .split("+")
      .map((key) => displayShortcutKey(platform, key, true))
      .join(platform === "macos" ? "" : "+"),
  };
}
