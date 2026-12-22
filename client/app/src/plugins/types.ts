import type * as Vue from "vue";
import type {
  pluginActions,
  PluginActionDefinition,
  PluginLayout,
  PluginShortcutDefinition,
} from "./layout-actions";
import type { WorkspaceShortcuts } from "../layout/workspace-shortcuts";
import type { ChatPlacement, ChatPlacementError } from "../layout/agent-layout";
import type { PaneAddress } from "../layout/model";
import type {
  UiCoordinator,
  ViewDefinition,
  ViewRegistry,
} from "../layout/registry";

export interface PluginManifest {
  schemaVersion: number;
  id: string;
  name: string;
  description: string;
  skills: string[];
  serviceEntry?: string;
  uiEntry?: string;
  kind?: "connection" | "source" | "tool";
  dependencies?: string[];
  exports?: string[];
  components?: string[];
  platforms?: ("macos" | "ios" | "windows")[];
  deviceSetup?: false | { version: number; instructions: string };
  minimumAppVersion?: string;
}
export interface InstalledPlugin {
  id: string;
  incarnation?: string;
  revision?: string;
  enabled: boolean;
  requiredAppVersion?: string;
  activationPending?: boolean;
  deviceSetupRequired?: boolean;
  manifest: PluginManifest | null;
  error: string | null;
}
export interface SetupPackage {
  pluginId: string;
  incarnation: string;
  revision: string;
}
export interface SetupOffer {
  revision: string;
  suggested: boolean;
  draft?: boolean;
  deferred?: boolean;
}
export interface PluginList {
  trusted?: boolean;
  offers?: Record<string, SetupOffer>;
  platform?: "macos" | "ios" | "windows";
  bundledGmailAvailable?: boolean | null;
  bundledGoogleAvailable?: boolean | null;
  plugins: InstalledPlugin[];
  revision: string | null;
}
export interface PluginSource {
  manifest: PluginManifest;
  serviceEntry: string | null;
  uiEntry: string | null;
  modules?: Record<string, string>;
  skills: { path: string; text: string }[];
}
export type PluginRequest =
  | { operation: "list"; knownRevision?: string }
  | { operation: "load"; pluginId: string; revision?: string }
  | { operation: "check"; pluginId: string }
  | { operation: "trust"; trusted?: boolean; deferred: readonly SetupPackage[] }
  | {
      operation: "adopt";
      package: SetupPackage;
      automatic: boolean;
      expectedRevision: string;
    }
  | {
      operation: "setEnabled";
      pluginId: string;
      enabled: boolean;
      expectedRevision: string | null;
    }
  | {
      operation: "uninstall";
      pluginId: string;
      expectedRevision: string | null;
    };
export interface PluginDisableSnapshot {
  id: string;
  pluginId: string;
  phase:
    "waiting" | "saving" | "disabled" | "cancelled" | "failed" | "uncertain";
  runningActions: readonly { pluginId: string; count: number }[];
  pendingRequests: number;
  error: string | null;
}
export type PluginDisableState = Omit<PluginDisableSnapshot, "phase"> & {
  phase: PluginDisableSnapshot["phase"] | "starting";
  stopRequested: boolean;
  checking: boolean;
};
export type PluginDisableRequest =
  | {
      operation: "begin";
      id: string;
      pluginId: string;
      expectedRevision: string | null;
    }
  | { operation: "status" | "cancel" | "stop"; id: string };

export interface PluginFileService {
  read(path: string): Promise<{ text: string; revision: string }>;
  write(
    path: string,
    text: string,
    expectedRevision: string | null,
  ): Promise<unknown>;
}
export interface PluginFileQuery {
  roots?: string[];
  extensions?: string[];
}
export interface PluginFileEntry {
  path: string;
  changeToken: string;
}
export type PluginFileChange =
  | { type: "reset"; files: PluginFileEntry[] }
  | { type: "changed"; paths: string[]; deleted: string[] }
  | { type: "error"; message: string };
export type PluginWriteResult =
  | {
      isError: boolean;
      change: {
        path: string;
        before: string | null;
        beforeRevision: string | null;
        after: string;
        afterRevision: string;
      };
      generatedTaskIds: string[];
      historyRevision: string | null;
      warning: string | null;
    }
  | { isError: true; outcome: unknown };

export interface PluginWorkspaceFiles extends PluginFileService {
  write(
    path: string,
    text: string,
    expectedRevision: string | null,
  ): Promise<PluginWriteResult>;
  edit(input: {
    path: string;
    expectedRevision: string;
    edits: { oldText: string; newText: string }[];
  }): Promise<PluginWriteResult>;
  list(query?: PluginFileQuery): Promise<PluginFileEntry[]>;
  search(query: PluginFileQuery & { text: string }): Promise<PluginFileEntry[]>;
  readMany(
    paths: string[],
  ): Promise<{ path: string; text: string; revision: string }[]>;
}
export interface PluginHttpRequest {
  url: string;
  method?: "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE";
  headers?: Record<string, string>;
  body?: string;
}
export interface PluginSocketAddress {
  host: string;
  port: number;
  timeoutMs?: number;
}
export interface PluginTlsOptions {
  timeoutMs?: number;
  alpnProtocols?: readonly string[];
  clientIdentity?: {
    certificateCredential: string;
    privateKeyCredential: string;
  };
}
export interface PluginSocket {
  readonly alpnProtocol: string | null;
  startTls(options?: PluginTlsOptions): Promise<string | null>;
  read(maxBytes: number, timeoutMs?: number): Promise<Uint8Array | null>;
  write(bytes: Uint8Array, timeoutMs?: number): Promise<void>;
  close(): Promise<void>;
}
export interface PluginProcessRequest {
  executable: string;
  args?: string[];
  timeoutMs?: number;
}
export interface PluginProcessCapability {
  available: boolean;
  platform: string;
  implementation: string;
  interpreter: string | null;
  interpreterDialect: string | null;
  interpreterArgs: string[];
  unavailableReason: string | null;
  ownership: string;
  detachedDescendantsContained: boolean;
  requiresPathBackedWorkspace: boolean;
  maxTimeoutMs: number;
  maxOutputBytesPerStream: number;
}
export interface PluginCommandOutput {
  text: string;
  capturedBytes: number;
  totalBytes: number;
  truncated: boolean;
  incomplete: boolean;
}
export interface PluginCommandResult {
  outcome: "exited" | "cancelled" | "timedOut";
  exitCode: number | null;
  signal: number | null;
  stdout: PluginCommandOutput;
  stderr: PluginCommandOutput;
}
export type PluginShellError =
  "unavailable" | "invalidRequest" | "spawnFailed" | "waitFailed";
export interface PluginProcessReply {
  isError: boolean;
  commandResult: { Ok: PluginCommandResult } | { Err: PluginShellError };
  beforeHistoryRevision: string | null;
  afterHistoryRevision: string | null;
  reconciliationError: string | null;
  attribution: "uncertainExternalChangesMayCoexist";
}
export type PluginExport = (
  args: unknown,
  context: PluginInvocationContext,
) => unknown | Promise<unknown>;
export interface PluginToolDescriptor {
  name: string;
  description: string;
  parameters: Record<string, unknown>;
}
export interface NativePluginUnavailable {
  pluginId: string | null;
  pluginName: string | null;
  reason: string;
  error: string;
  revision?: string;
  incarnation?: string;
}
export interface NativeServiceSnapshot {
  plugins: NativeServiceEntry[];
  unavailable?: NativePluginUnavailable[];
}
export interface NativeServiceEntry {
  pluginId: string;
  revision: string | null;
  incarnation: string;
  generation: number;
  tools: PluginToolDescriptor[];
  exports: string[];
  source: PluginSource;
}
export type PluginScheduleRule =
  | { kind: "once"; at: number }
  | { kind: "interval"; start: number; seconds: number }
  | { kind: "weekly"; time: string; weekdays: number[]; timeZone?: string };
export interface PluginScheduleDefinition {
  id: string;
  title: string;
  description: string;
  rule: PluginScheduleRule;
  catchUp: "skip" | "latest" | "all";
  allowMultipleDevices?: boolean;
  action:
    | { kind: "export"; name: string; args?: unknown }
    | { kind: "agent"; prompt: string };
}
export interface PluginServiceContributions {
  errorCodes?: string[];
  schedules?: PluginScheduleDefinition[];
  tools?: (PluginToolDescriptor & { execute: PluginExport })[];
  exports?: Record<string, PluginExport>;
}
export interface PluginInvocationContext extends PluginHostServices {
  readonly errors: { create(code: string): Error };
  readonly invocationId: string;
  readonly signal: AbortSignal;
  progress(value: unknown): void;
  readonly preview: {
    open(request: { viewId: string }): Promise<true>;
    step(
      request:
        | { action: "read"; selector?: string }
        | { action: "click"; selector: string }
        | { action: "fill"; selector: string; value: string }
        | { action: "capture" },
    ): Promise<string | true | { captured: true; mimeType: "image/png" }>;
    close(): Promise<true>;
  };
}
export interface PluginPromptOptions {
  model?: string;
  connectionId?: string;
}
export type PluginAiRequest =
  | { kind: "startChat"; prompt: string }
  | { kind: "prompt"; prompt: string; options?: PluginPromptOptions };
export interface PluginChatDraftOptions {
  attachments: { label: string; text: string }[];
  placement?: ChatPlacement;
}
export interface PluginChatDraft {
  conversationId: string;
  opened: boolean;
  destination?: PaneAddress;
  placementError?: ChatPlacementError | "unconfirmed";
}
export interface PluginChatStart {
  conversationId: string;
  started: boolean;
  opened: boolean;
  error?: string;
}
export interface PluginAi {
  startChat(prompt: string): Promise<PluginChatStart>;
  prompt(prompt: string, options?: PluginPromptOptions): Promise<string>;
}
type ManagedConnectionServices =
  import("./managed-connections").ManagedConnectionServices;
type HttpServices = import("./protocols/http").Services;
type OauthServices = import("./protocols/oauth").Services;
type ImapServices = import("./protocols/imap").Services;
type Pop3Services = import("./protocols/pop3").Services;
type OutboxServices = import("./protocols/outbox").Services;
type FormatsServices = import("./protocols/formats").Services;
type WebsocketServices = import("./protocols/websocket").Services;

export interface PluginHostServices
  extends
    ManagedConnectionServices,
    HttpServices,
    OauthServices,
    ImapServices,
    Pop3Services,
    OutboxServices,
    FormatsServices,
    WebsocketServices {
  readonly ai: PluginAi;
  readonly dependencies: {
    invoke(
      pluginId: string,
      exportName: string,
      args: unknown,
    ): Promise<unknown>;
  };
  readonly files: PluginWorkspaceFiles;
  readonly config: PluginFileService;
  readonly deviceConfig: { read(key: string): Promise<string | null> };
  readonly data: PluginFileService;
  readonly credentials: {
    get(name: string): Promise<string>;
    set(name: string, value: string): Promise<void>;
    remove(name: string): Promise<void>;
  };
  readonly process: {
    capability(): Promise<PluginProcessCapability>;
    run(request: PluginProcessRequest): Promise<PluginProcessReply>;
  };
  readonly documents: {
    fromFile(path: string): Promise<PluginDocumentOriginal>;
    fromHttp(
      request: Pick<PluginHttpRequest, "url" | "headers">,
    ): Promise<PluginDocumentOriginal>;
  };
  readonly network: {
    request(
      request: PluginHttpRequest,
    ): Promise<{ status: number; body: string }>;
    connectTcp(address: PluginSocketAddress): Promise<PluginSocket>;
    connectTls(
      address: PluginSocketAddress & PluginTlsOptions,
    ): Promise<PluginSocket>;
  };
}
export type PluginDocumentOriginal = {
  status?: number;
  original?: { id: string; size: number };
  error?:
    | "unsupported"
    | "permission"
    | "not-found"
    | "unavailable"
    | "cancelled"
    | "too-large";
};
/** See the [plugin host reference](./host-api.md) for view capabilities and call semantics. */
export interface PluginUiHost {
  readonly ai: PluginAi;
  readonly chat: {
    openDraft(options: PluginChatDraftOptions): Promise<PluginChatDraft>;
  };
  readonly themeApi?: 1;
  readonly themeVariables?: readonly string[];
  readonly localization: {
    text: typeof import("@situate/localization").t;
    error: typeof import("@situate/localization").localizeError;
  };
  readonly vue: Pick<
    typeof Vue,
    | "defineComponent"
    | "h"
    | "ref"
    | "useId"
    | "shallowRef"
    | "reactive"
    | "computed"
    | "readonly"
    | "watch"
    | "watchEffect"
    | "onMounted"
    | "onUnmounted"
    | "onBeforeUnmount"
    | "nextTick"
    | "compile"
  >;
  readonly ui: typeof import("./ui").ui;
  readonly navigation: Pick<UiCoordinator, "open" | "reveal">;
  readonly layout: PluginLayout;
  readonly actions: ReturnType<typeof pluginActions>;
  readonly service: {
    invoke(exportName: string, args: unknown): Promise<unknown>;
  };
  readonly dependencies: {
    invoke(
      pluginId: string,
      exportName: string,
      args: unknown,
    ): Promise<unknown>;
    component(pluginId: string, name: string): Vue.Component;
  };
}
export interface PluginUiContributions {
  components?: Record<string, Vue.Component>;
  views?: ViewDefinition[];
  shortcuts?: PluginShortcutDefinition[];
  actions?: PluginActionDefinition[];
  themes?: import("../settings/theme-tokens").ThemeDefinition[];
  settings?: ViewDefinition;
  dispose?: () => void | Promise<void>;
}
export interface PluginRuntimeOptions {
  scope: string;
  registry: ViewRegistry;
  coordinator: UiCoordinator;
  shortcuts?: WorkspaceShortcuts;
  isCurrent: () => boolean;
  builtinToolNames?: readonly string[];
  platform?: PluginList["platform"];
}
