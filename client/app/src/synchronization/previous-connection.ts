import { t } from "@situate/localization";

export type PreviousReason =
  | "folderChanged"
  | "serviceChanged"
  | "accountChanged"
  | "accessUnknown"
  | "accountDeleted"
  | "syncBlocked";

export function previousConnectionDescription(
  reason: PreviousReason | undefined,
  workspace: string,
) {
  switch (reason) {
    case "folderChanged":
      return t("syncConnection.folderChanged");
    case "serviceChanged":
      return t("syncConnection.serviceChanged", { workspace });
    case "accountChanged":
      return t("syncConnection.accountChanged");
    case "accountDeleted":
      return t("syncConnection.accountDeleted");
    default:
      return t("syncConnection.accessUnknown");
  }
}
