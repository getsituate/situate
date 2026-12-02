import copy from "../localization/en.synchronization.json";
import type { SyncStatus } from "./model";

export type SyncIndicatorStatus = SyncStatus | "signed-out";

export type SyncIndicatorState = {
  status: SyncIndicatorStatus;
  lastSyncedAt?: number;
};

export function indicatorLabel(status: SyncIndicatorStatus): string {
  return copy.indicator[status];
}

export function needsSyncAttention(status: SyncIndicatorStatus): boolean {
  return status === "conflict" || status === "limit" || status === "signed-out";
}
