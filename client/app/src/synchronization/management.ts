import type { DisplayNames } from "./display-names";
import { invoke } from "@tauri-apps/api/core";

export type ManagementOperation = {
  id: number[];
  intent: { kind: "fence"; deviceId: string } | { kind: "delete" };
};

type WithEmail<T> = T & { email: string };

export type ManagementRequest =
  | WithEmail<{
      action: "list" | "startDeletion" | "lookup";
    }>
  | WithEmail<{ action: "prepareFence"; deviceId: string }>
  | WithEmail<{
      action: "confirmFence" | "confirmDeletion";
      confirmationId: string;
    }>
  | WithEmail<{
      action: "verifyDeletionCode";
      challengeId: string;
      code: string;
    }>
  | WithEmail<{
      action: "retryOriginal" | "acknowledge";
      operationId: ManagementOperation["id"];
    }>
  | { action: "cancel"; id: string };

export type DevicesReply = DisplayNames & {
  kind: "devices";
  copyId: string;
  currentDeviceId: string;
  devices: string[];
};

type Rejection =
  | "staleState"
  | "unusableProof"
  | "invalidTransition"
  | "missingMaterial"
  | "capacity";

export type ManagementResult =
  | { kind: "idle" }
  | { kind: "pending"; operation: ManagementOperation }
  | {
      kind: "resolved";
      operation: ManagementOperation;
      outcome: { kind: "committed" } | { kind: "rejected"; reason: Rejection };
    };

export type ManagementReply =
  | ManagementResult
  | DevicesReply
  | { kind: "fencePrepared"; confirmationId: string; deviceId: string }
  | { kind: "deletionCode"; challengeId: string; expiresAt: number }
  | { kind: "deletionVerified"; confirmationId: string }
  | { kind: "acknowledged" }
  | { kind: "cancelled" };

export type ManagementDraft =
  | { kind: "fence"; id: string; deviceId: string }
  | { kind: "startDeletion" }
  | { kind: "code"; id: string }
  | { kind: "delete"; id: string };

export function workspaceSyncManagement(
  scope: string,
  request: ManagementRequest,
) {
  return invoke<ManagementReply>("workspace_sync_management", {
    scope,
    request,
  });
}
