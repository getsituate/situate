import { invoke } from "@tauri-apps/api/core";
import { t } from "@situate/localization";
import type { PreviousReason } from "./previous-connection";

export type ExchangePhase =
  | "checking"
  | "quiet"
  | "paused"
  | "signInRequired"
  | "reconciliationRequired"
  | "pending"
  | StorageBlockedPhase
  | "unavailable";

export type StorageBlockedPhase =
  "serviceStorageFull" | "localStorageFull" | "snapshotTooLarge";

export function isStorageBlocked(
  phase: ExchangePhase,
): phase is StorageBlockedPhase {
  return (
    phase === "serviceStorageFull" ||
    phase === "localStorageFull" ||
    phase === "snapshotTooLarge"
  );
}

export type ExchangeStatus = {
  bindingId: string;
  phase: ExchangePhase;
  reason?: PreviousReason;
  checkId: number | null;
  lastIntegratedAt: number | null;
  knownPending: boolean;
  conflictNoticeId?: string;
  preservedFiles?: PreservedFiles[];
};

export type PreservedFiles = { primary: string; copy: string };
export type ExchangeReply = {
  scope: string;
  status: ExchangeStatus | null;
  preservedFiles?: PreservedFiles[];
};
export const exchangeChanged = "workspace-sync-runtime-changed";

type Request =
  | { action: "status" | "syncNow" | "syncForClose" | "pause" }
  | { action: "dismissConflictNotice"; id: string }
  | { action: "resume"; email?: string };

export function workspaceExchange(scope: string, request: Request) {
  return invoke<ExchangeReply>("workspace_sync_runtime", { scope, request });
}

export function integratedTime(status: ExchangeStatus): Date | null {
  const time = status.lastIntegratedAt;
  if (time === null || !Number.isSafeInteger(time) || time <= 0) return null;
  const date = new Date(time);
  return Number.isNaN(date.getTime()) ? null : date;
}

export function exchangeLabel(status: ExchangeStatus) {
  switch (status.phase) {
    case "checking":
      return t("syncExchange.checking");
    case "quiet":
      if (status.knownPending) return t("syncExchange.pending");
      return integratedTime(status)
        ? t("syncExchange.current")
        : t("syncSetup.linked");
    case "pending":
      return t("syncExchange.pending");
    case "serviceStorageFull":
    case "localStorageFull":
    case "snapshotTooLarge":
      return t("syncExchange.storageBlocked");
    case "paused":
      return t("syncExchange.paused");
    case "unavailable":
      return t(
        status.reason
          ? "syncConnection.unavailable"
          : "syncExchange.unavailable",
      );
    case "signInRequired":
      return t("syncExchange.signInRequired");
    case "reconciliationRequired":
      return t("syncExchange.reconciliationRequired");
  }
}

export function exchangeNeedsAttention(status: ExchangeStatus) {
  return (
    !!status.reason ||
    status.phase === "signInRequired" ||
    status.phase === "reconciliationRequired" ||
    isStorageBlocked(status.phase)
  );
}
