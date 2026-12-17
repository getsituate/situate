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
  name?: string;
}

type Request =
  | { action: "availability" }
  | ({ action: "catalog"; email: string; after?: string } & Partial<Owner>)
  | { action: "access" | "retire"; email: string; selected: CopySelection }
  | {
      action: "openExisting";
      email: string;
      selected: CopySelection;
      binding: string;
    }
  | { action: "unlock"; email: string; selected: CopySelection; key: string }
  | {
      action: "download";
      email: string;
      selected: CopySelection;
      parent: string;
      name: string;
      destination: string;
      separateFrom?: string;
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
  | { kind: "existing"; binding: string; folder: string }
  | { kind: "access"; unlocked: boolean }
  | { kind: "approvalPending" | "opened" | "retired" };

export function syncRestore(request: Request) {
  return invoke<Reply>("sync_restore", { request });
}

export async function catalogForCopy(
  email: string,
  { account, device, copy }: CopySelection,
): Promise<Catalog> {
  let after: string | undefined;
  do {
    const page = await syncRestore({
      action: "catalog",
      email,
      account,
      device,
      after,
    });
    if (
      page.kind !== "catalog" ||
      page.account !== account ||
      page.device !== device
    )
      throw "syncRestore.accountChanged";
    if (page.copies.includes(copy)) return page;
    after = page.next ?? undefined;
  } while (after);
  throw "syncManagement.selectionChanged";
}
