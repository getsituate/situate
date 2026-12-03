import { Channel, invoke } from "@tauri-apps/api/core";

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
  | { kind: "status"; status: SetupStatus | null }
  | { kind: "key"; key: string; confirmationId: string }
  | { kind: "resume" | "published" | "cancelled" };

export type UploadProgress = { uploaded: number; total: number };

export function workspaceSyncSetup(
  scope: string,
  request: SetupRequest,
  onProgress?: (progress: UploadProgress) => void,
) {
  const progress = onProgress ? new Channel(onProgress) : undefined;
  return invoke<SetupReply>("workspace_sync_setup", {
    scope,
    request,
    progress,
  });
}
