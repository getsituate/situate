export const workingMethodPath = ".situate/working-method.md";
export const workspaceDocuments = ["about", "method"] as const;
export type WorkspaceDocument = (typeof workspaceDocuments)[number];

export function workspaceDocumentKind(
  path: string,
  aboutPath: string | undefined,
): WorkspaceDocument | undefined {
  if (path === workingMethodPath) return "method";
  if (path === aboutPath) return "about";
}

export function workspaceDescriptionTooLong(
  path: string,
  text: string,
  aboutPath: string | undefined,
): boolean {
  return path === aboutPath && new TextEncoder().encode(text).length > 16_384;
}
