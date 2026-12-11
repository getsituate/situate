import { t } from "@situate/localization";

export type PreviousReason =
  "serviceChanged" | "accountChanged" | "accessUnknown" | "accountDeleted";

export function previousConnectionDescription(
  reason: PreviousReason | undefined,
  workspace: string,
) {
  switch (reason) {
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
