import type { DisplayNames } from "./display-names";
import { Channel, invoke } from "@tauri-apps/api/core";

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
  | { action: "access"; email: string; selected: CopySelection }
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
  | { kind: "approvalPending" | "opened" };

export async function syncRestore(
  request: Request,
  onProgress?: (percent: number) => void,
) {
  if (!onProgress) return invoke<Reply>("sync_restore", { request });
  const progress = new Channel(onProgress);
  try {
    return await invoke<Reply>("sync_restore", { request, progress });
  } finally {
    progress.onmessage = () => {};
  }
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
