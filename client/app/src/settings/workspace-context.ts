import { invoke } from "@tauri-apps/api/core";
import { t } from "@situate/localization";
import { request, type WorkspaceSession } from "../files/sessions";
import type { ViewTarget } from "../layout/navigation";

import {
  workspaceDocumentKind,
  type WorkspaceDocument,
} from "../files/workspace-documents";
export {
  workingMethodPath,
  workspaceDocuments,
  workspaceDocumentKind,
  type WorkspaceDocument,
} from "../files/workspace-documents";

export const workspaceContextTarget: ViewTarget = {
  kind: "view",
  viewId: "settings",
  contentId: "context",
};

export function workspaceDocumentTitle(document: WorkspaceDocument): string {
  return t(
    document === "about" ? "workspaceContext.about" : "workspaceContext.method",
  );
}
export function workspaceReferenceLabel(
  path: string,
  aboutPath: string | undefined,
): string {
  const document = workspaceDocumentKind(path, aboutPath);
  return document ? workspaceDocumentTitle(document) : path;
}

export async function resolveWorkspaceContextPath(
  scope: string,
): Promise<string> {
  const path = await invoke<unknown>("workspace_context_document", { scope });
  if (
    typeof path !== "string" ||
    !/^\.situate-context-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}\.md$/.test(
      path,
    )
  )
    throw new Error("workspaceContext.openFailed");
  return path;
}

export async function readWorkspaceDocument(
  session: WorkspaceSession,
  path: string,
) {
  const reply = await request(session, { operation: "read", path });
  if (reply.status === "deleted") return null;
  if (reply.status !== "ok" || reply.document?.path !== path)
    throw new Error(reply.message ?? "files.theFileCouldNotBeRead");
  return reply.document;
}

export interface WorkspaceContextChat {
  document: WorkspaceDocument;
  expectedRevision?: string;
}

export async function createWorkspaceContextChat(
  scope: string,
  { document, expectedRevision }: WorkspaceContextChat,
): Promise<string> {
  const id = await invoke<unknown>("workspace_context_chat_draft", {
    scope,
    document,
    title: workspaceDocumentTitle(document),
    ...(expectedRevision ? { expectedRevision } : {}),
  });
  if (typeof id !== "string" || !id)
    throw new Error("ai.conversationCouldNotBeCreated");
  return id;
}
