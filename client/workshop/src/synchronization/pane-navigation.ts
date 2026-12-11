import type { SettingsPage } from "../settings/model";
import {
  activeTab,
  createTabsState,
  currentTarget,
  reduceTabs,
  type SettingsTarget,
  type TabsState,
  type ViewTarget,
} from "../tabs/model";
import { linkedRemote, openSyncPage, type SyncStore } from "./model";

const syncOverview = "settings:synchronization";
const accountPrefix = "settings:situate-account/";

type SettingsDestination =
  | { page: SettingsPage | null; section: "overview" }
  | { page: "synchronization"; section: "conflicts" }
  | { page: "situate-account"; section: "account"; remoteId: string };

export function settingsDestination(
  target: ViewTarget,
): SettingsDestination | null {
  if (target === "settings") return { page: null, section: "overview" };
  if (target.startsWith(accountPrefix))
    return {
      page: "situate-account",
      section: "account",
      remoteId: target.slice(accountPrefix.length),
    };
  if (target === "settings:synchronization/conflicts")
    return { page: "synchronization", section: "conflicts" };
  if (target.startsWith("settings:"))
    return {
      page: target.slice("settings:".length) as SettingsPage,
      section: "overview",
    };
  return null;
}

export function settingsTarget(page: SettingsPage | null): SettingsTarget {
  return page ? `settings:${page}` : "settings";
}

export function syncAccountTarget(remoteId: string): SettingsTarget {
  return `settings:situate-account/${remoteId}`;
}

export function activeSyncPane(tabs: TabsState) {
  const tab = activeTab(tabs);
  return tab?.panes[tab.active];
}

export function syncPageForTarget(
  target: ViewTarget,
  workspaceId: string,
  store: SyncStore,
) {
  const destination = settingsDestination(target);
  if (
    destination?.page === "situate-account" &&
    destination.section === "overview"
  )
    return {
      ...openSyncPage("account", workspaceId, store.accounts),
      mode: "settings" as const,
    };
  if (
    destination?.page !== "synchronization" &&
    destination?.page !== "situate-account"
  )
    return null;
  const page = openSyncPage("settings", workspaceId, store.accounts);
  if (destination.section === "account") {
    const remote = linkedRemote(store, workspaceId);
    page.step = "account-settings";
    if (
      remote?.id === destination.remoteId &&
      store.accounts.includes(remote.account)
    )
      page.account = remote.account;
  } else if (destination.section === "conflicts") page.step = "conflicts";
  return page;
}

export function createSyncTabs(
  initial: "chat" | "day" | "synchronization" = "chat",
): TabsState {
  const tabs = createTabsState("tabs-empty");
  activeSyncPane(tabs)!.history = [initial === "day" ? "day" : "chat"];
  return initial === "synchronization"
    ? reduceTabs(tabs, { type: "navigate", view: syncOverview })
    : tabs;
}

export function syncPaneAddress(tabs: TabsState) {
  const pane = activeSyncPane(tabs);
  return pane ? { id: pane.id, target: currentTarget(pane) } : null;
}
