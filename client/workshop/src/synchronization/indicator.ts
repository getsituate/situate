import copy from "../localization/en.synchronization.json";
import type { UploadProgress, SyncStatus } from "./model";

export type SyncIndicatorStatus =
  SyncStatus | "signed-out" | "connection-unavailable";

export type SyncIndicatorState = {
  status: SyncIndicatorStatus;
  lastSyncedAt?: number;
  upload?: UploadProgress;
};

export function uploadLabel(status: SyncIndicatorStatus): string | undefined {
  if (status === "sending") return copy.uploadInProgress;
  if (status === "offline") return copy.uploadInterrupted;
}

export function indicatorLabel(status: SyncIndicatorStatus): string {
  return copy.indicator[status];
}

export function needsSyncAttention(status: SyncIndicatorStatus): boolean {
  return (
    status === "conflict" ||
    status === "limit" ||
    status === "signed-out" ||
    status === "connection-unavailable"
  );
}
