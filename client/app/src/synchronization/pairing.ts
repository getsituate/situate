import { invoke } from "@tauri-apps/api/core";
import type { CopySelection } from "./restore";

export interface PairingDeviceChoice {
  id: string;
  label: string;
}

type Request =
  | {
      action: "start";
      email: string;
      selected: CopySelection;
      approver: string;
    }
  | { action: "poll" | "confirmMatch" | "decline" | "close"; attempt: string };

type Reply =
  | { kind: "started"; attempt: string }
  | { kind: "comparing"; code: string }
  | {
      kind:
        | "waitingForCode"
        | "awaitingDecision"
        | "waitingForPeer"
        | "admitted"
        | "declined"
        | "closed";
    };

export function syncPairing(request: Request) {
  return invoke<Reply>("sync_pairing", { request });
}
