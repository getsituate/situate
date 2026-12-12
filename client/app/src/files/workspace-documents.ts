export const workingMethodPath = ".situate/working-method.md";
export const workspaceDocuments = ["about", "method"] as const;
export type WorkspaceDocument = (typeof workspaceDocuments)[number];

export function workspaceDocumentKind(
  path: string,
): WorkspaceDocument | undefined {
  if (path === workingMethodPath) return "method";
  if (
    /^\.situate-context-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}\.md$/.test(
      path,
    )
  )
    return "about";
}

export function workspaceDescriptionTooLong(
  path: string,
  text: string,
): boolean {
  return (
    workspaceDocumentKind(path) === "about" &&
    new TextEncoder().encode(text).length > 16_384
  );
}
