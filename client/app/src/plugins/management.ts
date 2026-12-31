import type { DeepReadonly } from "vue";
import { t } from "@situate/localization";
import type { RuntimePlugin } from "./runtime";
import type { WorkspaceUi } from "../layout/runtime";
import { selectedTab } from "../layout/model";
import { currentEntry, sameTarget } from "../layout/navigation";
import type { NavigationTicket } from "../layout/session";

export type PluginManagementUi = Pick<
  WorkspaceUi,
  "plugins" | "coordinator" | "registry" | "session"
>;

export function isPluginCopy(id: string) {
  return /-conflict-[0-9a-f]{32}$/u.test(id);
}

export function pluginDisplayName(plugin: DeepReadonly<RuntimePlugin>) {
  const name = plugin.manifest?.name || plugin.id;
  return isPluginCopy(plugin.id)
    ? t("syncExchange.pluginCopy", { name })
    : name;
}

export function pluginManagementGroup(plugin: DeepReadonly<RuntimePlugin>) {
  return plugin.manifest?.kind ?? "tool";
}

export function pluginSettingsId(
  plugin: DeepReadonly<RuntimePlugin> | undefined,
): string | undefined {
  return plugin?.enabled && plugin.status === "loaded"
    ? plugin.settingsId
    : undefined;
}

export async function openPluginSettings(
  ui: PluginManagementUi,
  plugin: DeepReadonly<RuntimePlugin> | undefined,
  ticket?: NavigationTicket,
) {
  const viewId = pluginSettingsId(plugin);
  if (!viewId) return false;
  if (!ui.registry.definitions.has(viewId)) return false;
  const target = { kind: "view", viewId } as const;
  if (!ticket) {
    const layout = ui.session.state.document?.layout;
    const tab = layout && selectedTab(layout);
    const pane = tab?.panes.find((item) => item.id === tab.activePaneId);
    if (pane && sameTarget(currentEntry(pane.navigation).target, target))
      return true;
  }
  return ui.coordinator.open(target, ticket);
}
