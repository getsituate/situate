import copy from "../localization/en.synchronization.json";
import type { UploadProgress, SyncStatus } from "./model";

export type SyncIndicatorStatus =
  SyncStatus | "signed-out" | "connection-unavailable";

export type SyncIndicatorState = {
  status: SyncIndicatorStatus;
  lastSyncedAt?: number;
  upload?: UploadProgress;
};

const dateFormat = new Intl.DateTimeFormat("en", {
  month: "short",
  day: "numeric",
  hour: "numeric",
  minute: "2-digit",
});

export function formatLastSync(timestamp?: number) {
  if (timestamp === undefined) return null;
  const date = new Date(timestamp);
  return { iso: date.toISOString(), label: dateFormat.format(date) };
}

export function uploadLabel(status: SyncIndicatorStatus): string | undefined {
  if (status === "sending") return copy.uploadInProgress;
  if (status === "offline") return copy.uploadInterrupted;
}

export function indicatorLabel(status: SyncIndicatorStatus): string {
  return copy.indicator[status];
}

export function indicatorIcon(status: SyncIndicatorStatus) {
  if (needsSyncAttention(status)) return "sync-attention";
  if (status === "idle") return "sync-current";
  if (status === "sending") return "sync-transfer";
  return "sync-offline";
}

export function needsSyncAttention(status: SyncIndicatorStatus): boolean {
  return (
    status === "conflict" ||
    status === "limit" ||
    status === "signed-out" ||
    status === "connection-unavailable"
  );
}
