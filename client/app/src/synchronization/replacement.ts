import { invoke } from "@tauri-apps/api/core";

type OperationId = readonly number[];

type Request =
  | { action: "status" }
  | { action: "prepare"; email: string; attemptId: string }
  | { action: "cancel" | "confirmSaved"; attemptId: string }
  | {
      action: "check" | "retryOriginal";
      email: string;
      operationId: OperationId;
    };

export type ReplacementStatus =
  { kind: "ready" } | { kind: "pending"; operationId: OperationId };

export type ReplacementReply =
  | ReplacementStatus
  | { kind: "key"; key: string; expiresInSeconds: number }
  | { kind: "committed" | "rejectedStale" | "unconfirmed" | "cancelled" };

export function workspaceSyncReplacement(scope: string, request: Request) {
  return invoke<ReplacementReply>("workspace_sync_replacement", {
    scope,
    request,
  });
}
