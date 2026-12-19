import { invoke } from "@tauri-apps/api/core";

export type RestartRequest =
  | { action: "preview" | "cancelPreview" }
  | { action: "prepare"; email: string; preview: string }
  | {
      action: "confirmSaved" | "confirmReplacement";
      email: string;
      confirmation: string;
    }
  | { action: "resume" | "sendCode" | "retryOriginal"; email: string }
  | { action: "verifyCode"; email: string; code: string };

export type RestartPreview = {
  kind: "preview";
  folder: string;
  copy: string;
  preview: string;
};
export type RestartReply =
  | RestartPreview
  | {
      kind: "recoveryKey";
      successor: string;
      confirmation: string;
      key: string;
    }
  | { kind: "readyToReplace"; successor: string; confirmation: string }
  | {
      kind: "resumeUpload" | "readyForCode" | "codeRequested" | "rebound";
      successor: string;
    }
  | { kind: "cutoverUnconfirmed" | "originalRetained" | "cancelled" };

export function workspaceSyncRestart(scope: string, request: RestartRequest) {
  return invoke<RestartReply>("workspace_sync_restart", { scope, request });
}
