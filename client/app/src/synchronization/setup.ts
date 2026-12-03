import { invoke } from "@tauri-apps/api/core";
import type { ExchangeStatus } from "./exchange-status";

export type SetupStatus = "local" | "pending" | "published" | "linked";

type SetupRequest =
  | { action: "status" }
  | { action: "cancel"; attemptId: string }
  | {
      action: "prepare" | "resumeUpload";
      email: string;
      attemptId: string;
    }
  | {
      action: "startUpload";
      email: string;
      attemptId: string;
      confirmationId: string;
    };

type SetupReply =
  | { kind: "status"; status: SetupStatus | null; transfer?: Transfer }
  | { kind: "key"; key: string; confirmationId: string }
  | { kind: "resume" | "published" | "cancelled" };

export type UploadProgress = { uploaded: number; total: number };
export type Transfer =
  | { state: "working"; progress: UploadProgress | null }
  | { state: "attention"; progress: UploadProgress | null; capacity: boolean };
export type TransferEvent = { scope: string; transfer: Transfer | null };
export type SetupSnapshot = {
  status: SetupStatus;
  transfer: Transfer | null;
  exchange?: ExchangeStatus | null;
};

export function workspaceSyncSetup(scope: string, request: SetupRequest) {
  return invoke<SetupReply>("workspace_sync_setup", { scope, request });
}
