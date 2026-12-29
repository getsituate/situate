import { t } from "@situate/localization";
import type { SetupSnapshot } from "./setup";
import { exchangeLabel } from "./exchange-status";

export function syncStatusLabel({ status, transfer, exchange }: SetupSnapshot) {
  if (status === "previousUnavailable") return t("syncConnection.unavailable");
  if (transfer?.state === "waitingForReplies")
    return t("syncSetup.waitingForReplies");
  if (!transfer && exchange) return exchangeLabel(exchange);
  return t(
    transfer?.state === "working"
      ? "syncSetup.uploading"
      : transfer?.state === "attention"
        ? "syncSetup.interrupted"
        : status === "published"
          ? "syncSetup.published"
          : status === "linked"
            ? "syncSetup.linked"
            : status === "pending"
              ? "syncSetup.pending"
              : "syncSetup.localStatus",
  );
}
