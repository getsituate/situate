import { invoke } from "@tauri-apps/api/core";

type Request =
  | { action: "review"; email: string }
  | { action: "sendCode" | "confirm" | "cancel"; flow: string }
  | { action: "verifyCode"; flow: string; code: string };

type Reply =
  | {
      kind: "review";
      flow: string;
      account: string;
      device: string;
      copies: string[];
      workspaceNames?: Record<string, string>;
    }
  | { kind: "codeSent" | "verified" | "cancelled" }
  | { kind: "deleted"; credentialCleanupPending: boolean };

export function syncAccountDeletion(request: Request, scope?: string) {
  return invoke<Reply>("sync_account_deletion", { request, scope });
}
