import type { DisplayNames } from "./display-names";
import { invoke } from "@tauri-apps/api/core";
import type { CopySelection } from "./restore";

export type PairingStart =
  | {
      action: "start";
      email: string;
      selected: CopySelection;
      approver: string;
    }
  | {
      action: "join";
      email: string;
      scope: string;
      after: number[] | null;
      offer: number[];
    };

type Request =
  | PairingStart
  | { action: "references"; scope: string }
  | { action: "inbox"; email: string; scope: string; after: number[] | null }
  | { action: "poll" | "confirmMatch" | "decline" | "close"; attempt: string };

export type PairingInbox = DisplayNames & {
  kind: "offers";
  offers: { attempt: number[]; requester: string }[];
  next: number[] | null;
};

type Reply =
  | PairingInbox
  | { kind: "references"; copy: string; device: string }
  | { kind: "started"; attempt: string; request: number[] }
  | { kind: "comparing"; code: string }
  | {
      kind:
        | "waitingForCode"
        | "awaitingDecision"
        | "waitingForPeer"
        | "accountBusy"
        | "admitted"
        | "grantSent"
        | "declined"
        | "closed";
    };

export function syncPairing(request: Request) {
  return invoke<Reply>("sync_pairing", { request });
}
