import { invoke } from "@tauri-apps/api/core";
import type { ExchangeStatus } from "./exchange-status";
import type { PreviousReason } from "./previous-connection";

export type SetupStatus =
  | "local"
  | "pending"
  | "published"
  | "linked"
  | "previousUnavailable"
  | "localAfterPrevious";

export type PreviousConnection = {
  bindingId: string;
  reason: PreviousReason;
  email?: string;
  folderCheck?: string;
};

type SetupRequest =
  | { action: "status" }
  | {
      action: "useLocal";
      bindingId: string;
      reason: PreviousReason;
      folderCheck?: string;
    }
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
  | {
      kind: "status";
      status: SetupStatus | null;
      transfer?: Transfer;
      previous?: PreviousConnection;
    }
  | { kind: "key"; key: string; confirmationId: string }
  | { kind: "resume" | "published" | "cancelled" };

export type UploadProgress = { uploaded: number; total: number };
export type Transfer =
  | { state: "waitingForReplies" }
  | { state: "working"; progress: UploadProgress | null }
  | { state: "attention"; progress: UploadProgress | null; capacity: boolean };
export type TransferEvent = { scope: string; transfer: Transfer | null };
export type SetupSnapshot = {
  status: SetupStatus;
  transfer: Transfer | null;
  exchange?: ExchangeStatus | null;
  previous?: PreviousConnection;
};

export function workspaceSyncSetup(scope: string, request: SetupRequest) {
  return invoke<SetupReply>("workspace_sync_setup", { scope, request });
}
