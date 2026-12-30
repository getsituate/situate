import { invoke } from "@tauri-apps/api/core";
import { t, type MessageKey } from "@situate/localization";
import type { SyncProblem } from "../diagnostics/sync";
import type { PreviousReason } from "./previous-connection";

const blockedChanges = {
  pluginsBlocked: "syncExchange.pluginsBlocked",
  conversationsBlocked: "syncExchange.conversationsBlocked",
  mixedChangesBlocked: "syncExchange.mixedChangesBlocked",
  mergeBlocked: "syncExchange.mergeBlocked",
  applyInterrupted: "syncExchange.applyInterrupted",
} as const;

export function needsResolution(phase: ExchangePhase) {
  return (
    phase === "reconciliationRequired" || Object.hasOwn(blockedChanges, phase)
  );
}

const checkMessages = {
  ...blockedChanges,
  serviceStorageFull: "syncExchange.serviceStorageFull",
  localStorageFull: "syncExchange.localStorageFull",
  snapshotTooLarge: "syncExchange.snapshotTooLarge",
  pluginManifestUnreadable: "syncExchange.pluginManifestUnreadable",
  updateRequired: "syncExchange.updateRequired",
  connectionFailed: "syncExchange.connectionFailed",
  downloadInvalid: "syncExchange.downloadInvalid",
  uploadUnconfirmed: "syncExchange.uploadUnconfirmed",
  unavailable: "syncExchange.unavailableHelp",
} as const satisfies Record<string, MessageKey>;

export type FailedCheck = keyof typeof checkMessages;
export type ExchangePhase =
  | "checking"
  | "quiet"
  | "paused"
  | "signInRequired"
  | "reconciliationRequired"
  | "pending"
  | FailedCheck;

export function isFailedCheck(phase: ExchangePhase): phase is FailedCheck {
  return Object.hasOwn(checkMessages, phase);
}

export function checkMessage(phase: FailedCheck) {
  const key: MessageKey = checkMessages[phase];
  return t(key);
}

export function problemCode(phase: ExchangePhase) {
  if (isFailedCheck(phase)) return checkMessages[phase];
  if (phase === "signInRequired") return "syncExchange.signInRequired";
  if (phase === "reconciliationRequired")
    return "syncExchange.reconciliationHelp";
  return "syncExchange.pending";
}

export type ExchangeStatus = {
  bindingId: string;
  phase: ExchangePhase;
  reason?: PreviousReason;
  problem?: SyncProblem;
  checkId: number | null;
  lastIntegratedAt: number | null;
  knownPending: boolean;
  conflictNoticeId?: string;
  preservedFiles?: PreservedFiles[];
};

export type PreservedFiles =
  | { kind?: "file"; primary: string; copy: string }
  | { kind: "savedEdit"; copy: string }
  | { kind: "plugin"; name: string; copy: string }
  | { kind: "pluginDraft"; name: string; plugin: string; copy: string }
  | { kind: "conversation"; title: string; copy: string };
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
    case "pluginsBlocked":
    case "conversationsBlocked":
    case "mixedChangesBlocked":
    case "mergeBlocked":
    case "applyInterrupted":
      return t("syncExchange.blockedTitle");
    case "serviceStorageFull":
    case "localStorageFull":
    case "snapshotTooLarge":
      return t("syncExchange.storageBlocked");
    case "connectionFailed":
      return t("syncExchange.connectionFailedTitle");
    case "downloadInvalid":
      return t("syncExchange.downloadInvalidTitle");
    case "uploadUnconfirmed":
      return t("syncExchange.uploadUnconfirmedTitle");
    case "pluginManifestUnreadable":
      return t("syncExchange.pluginManifestUnreadableTitle");
    case "updateRequired":
      return t("syncExchange.updateRequiredTitle");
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
    (isFailedCheck(status.phase) &&
      status.phase !== "connectionFailed" &&
      (status.phase !== "unavailable" || !!status.problem))
  );
}
