import type { DisplayNames } from "./display-names";
import { invoke } from "@tauri-apps/api/core";
import type {
  ManagementReply,
  ManagementRequest,
  ManagementResult,
} from "./management";

export type ChooserOwner = { account: string; device: string };
export type ChooserSelection = { owner: ChooserOwner; copyId: string };

export type ChooserCatalog = DisplayNames & {
  kind: "catalog";
  owner: ChooserOwner;
  copies: string[];
  next: string | null;
};

export type ChooserDeletion = {
  kind: "deletion";
  copyId: string;
  outcome: Exclude<ManagementResult, { kind: "idle" }>;
};

type ChooserRequest =
  | { action: "catalog"; email: string; after?: string; owner?: ChooserOwner }
  | ({ action: "manage"; request: ManagementRequest } & ChooserSelection)
  | { action: "checkDeletion"; email: string; owner: ChooserOwner }
  | {
      action: "acknowledgeDeletion";
      email: string;
      owner: ChooserOwner;
      operationId: number[];
    };

export function chooserManagement(request: ChooserRequest) {
  return invoke<
    | ChooserCatalog
    | ChooserDeletion
    | { kind: "noPendingDeletion" }
    | ManagementReply
  >("sync_chooser_management", { request });
}

export async function manageChooserCopy(
  selection: ChooserSelection,
  request: ManagementRequest,
): Promise<ManagementReply> {
  const reply = await chooserManagement({
    action: "manage",
    ...selection,
    request,
  });
  if (
    reply.kind === "catalog" ||
    reply.kind === "deletion" ||
    reply.kind === "noPendingDeletion"
  )
    throw new Error();
  return reply;
}
