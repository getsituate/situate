import type { DisplayNames } from "./display-names";
import { invoke } from "@tauri-apps/api/core";

interface Owner {
  account: string;
  device: string;
}

export interface RestoreAccount extends Owner {
  email: string;
}

export interface CopySelection extends Owner {
  copy: string;
}

export interface RestoreCopy extends RestoreAccount {
  copy: string;
  devices: readonly string[];
  name?: string;
  deviceNames?: DisplayNames["deviceNames"];
}

type Request =
  | { action: "availability" }
  | ({ action: "catalog"; email: string; after?: string } & Partial<Owner>)
  | { action: "access" | "retire"; email: string; selected: CopySelection }
  | { action: "unlock"; email: string; selected: CopySelection; key: string }
  | {
      action: "download";
      email: string;
      selected: CopySelection;
      parent: string;
      name: string;
      destination: string;
    };

export type Catalog = Owner &
  DisplayNames & {
    kind: "catalog";
    copies: string[];
    next: string | null;
    approvingDevices: Record<string, string[]>;
  };

type Reply =
  | { kind: "availability"; available: boolean }
  | Catalog
  | { kind: "access"; unlocked: boolean }
  | { kind: "approvalPending" | "opened" | "retired" };

export function syncRestore(request: Request) {
  return invoke<Reply>("sync_restore", { request });
}
