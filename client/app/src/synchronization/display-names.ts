import { t } from "@situate/localization";

export type DisplayNames = {
  workspaceNames?: Record<string, string>;
  deviceNames?: Record<string, string>;
};

export function workspaceLabel(id: string, names?: DisplayNames) {
  return names?.workspaceNames?.[id] ?? t("syncIdentity.unnamedWorkspace");
}

export function deviceLabel(id: string, names?: DisplayNames) {
  return names?.deviceNames?.[id] ?? t("syncIdentity.unnamedDevice");
}
