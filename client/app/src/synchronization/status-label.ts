import { t } from "@situate/localization";
import type { SetupSnapshot } from "./setup";

export function syncStatusLabel({ status, transfer }: SetupSnapshot) {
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
