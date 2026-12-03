import { invoke } from "@tauri-apps/api/core";

export type ReconnectCandidate = {
  kind: "prepared";
  confirmationId: string;
  folder: string;
  copy: string;
};

type Request =
  | { action: "prepare"; email: string }
  | { action: "confirm" | "cancel"; confirmationId: string };

export function workspaceReconnect(scope: string, request: Request) {
  return invoke<ReconnectCandidate | { kind: "resumed" | "cancelled" }>(
    "workspace_sync_reconnect",
    { scope, request },
  );
}
