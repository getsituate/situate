import { invoke } from "@tauri-apps/api/core";

export type ConflictItem = {
  id: string;
  kind: "text" | "binary" | "plugin";
  name: string;
  context?: string;
};

export type ConflictOffer = {
  bindingId: string;
  token: string;
  items: ConflictItem[];
};

export type ConflictSide =
  | { kind: "text"; path: string; text: string }
  | { kind: "binary"; path: string; byteLength: number; revision: string }
  | { kind: "plugin"; version: string; revision: string }
  | { kind: "previewUnavailable"; path: string; byteLength: number }
  | { kind: "absent" | "unproven" };

export type ConflictComparison = {
  bindingId: string;
  token: string;
  itemId: string;
  local: ConflictSide;
  incoming: ConflictSide;
};

export function workspaceConflictOffer(scope: string) {
  return invoke<ConflictOffer | null>("workspace_sync_conflict_offer", {
    scope,
  });
}

export function workspaceConflictComparison(
  scope: string,
  token: string,
  itemId: string,
) {
  return invoke<ConflictComparison>("workspace_sync_conflict_compare", {
    scope,
    token,
    itemId,
  });
}
