import { invoke } from "@tauri-apps/api/core";
import { localizeProvidedText } from "@situate/localization";

export interface Workspace {
  id: string;
  name: string;
  display: string;
}
export function supportsWorkspaceSync(
  scope: string | undefined,
  mobile = false,
): boolean {
  return !!scope && (!mobile || scope.startsWith("ios-documents:"));
}

export function isIosProviderWorkspace(scope?: string): boolean {
  return scope?.startsWith("ios:") ?? false;
}

export function displayWorkspaceName(workspace: Workspace): string {
  return workspace.id === "ios-documents:" ||
    workspace.id === "android-documents:"
    ? localizeProvidedText(workspace.name)
    : workspace.name;
}
export interface Snapshot {
  ready: boolean;
  mobile: boolean;
  firstDayCreation?: boolean;
  workspaceContextPath?: string;
  known: Workspace[];
  open: Workspace[];
  current: Workspace | null;
  aiSetup?: boolean;
  deviceSetup?: boolean;
  onboarding?: boolean;
  onboardingFlow?: "firstDay" | "legacy";
  failures: { location: Workspace; message: string }[];
  restoreSaveError?: string;
  error: string | null;
}
export type Action =
  | "entry"
  | "create"
  | "pick"
  | "open"
  | "showFolder"
  | "remove"
  | "close"
  | "regrant"
  | "reload"
  | "background"
  | "quit"
  | "ai-setup-done";
export type RunAction = (
  action: Action,
  id?: string,
  name?: string,
  accent?: import("../settings/accents").Accent,
  closeWithPendingSync?: boolean,
) => Promise<boolean>;
export const snapshot = (options?: {
  takeFailures: boolean;
}): Promise<Snapshot> => invoke("workspace_snapshot", options);
export const chooseParent = (pick: boolean): Promise<Workspace | null> =>
  invoke("workspace_parent", { pick });
export interface SetupWorkspace {
  name: string;
  parent: Workspace;
  accent: import("../settings/accents").Accent;
  revision: string | null;
}
export const setupDetails = (scope: string): Promise<SetupWorkspace> =>
  invoke("workspace_setup_details", { scope });
export const updateSetupWorkspace = (
  scope: string,
  parent: string,
  name: string,
  accent: SetupWorkspace["accent"],
  revision: string | null,
): Promise<string> =>
  invoke("workspace_setup_update", { scope, parent, name, accent, revision });
export const preflight = (parent: string, name: string): Promise<string> =>
  invoke("workspace_preflight", { parent, name });
export const action: RunAction = (
  action,
  id,
  name,
  accent,
  closeWithPendingSync,
) =>
  invoke("workspace_action", {
    action,
    id: id ?? null,
    name: name ?? null,
    ...(accent ? { accent } : {}),
    ...(closeWithPendingSync ? { closeWithPendingSync: true } : {}),
  });

export function workspaceDestination(display: string, name: string): string {
  if (/^(?:[a-z]:\\|\\\\)/iu.test(display)) {
    return `${display.replace(/\\$/u, "")}\\${name}`;
  }
  return `${localizeProvidedText(display).replace(/\/$/u, "")}/${name}`;
}

export function nameError(name: string): string {
  if (!name.trim() || name === "." || name === "..")
    return "workspace.enterAWorkspaceName";
  if (
    // eslint-disable-next-line no-control-regex -- Workspace names must reject filesystem control characters.
    /[\u0000-\u001f\u007f-\u009f/\\<>:"|?*]/u.test(name) ||
    /[. ]$/u.test(name) ||
    new TextEncoder().encode(name).length > 240
  ) {
    return "workspace.useANameOfAtMost240BytesWithout";
  }
  if (/^(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])(?:\.|$)/iu.test(name))
    return "workspace.thisNameIsReservedByTheOperatingSystem";
  return "";
}
