import type {
  PluginAi,
  PluginAiRequest,
  PluginChatStart,
  PluginHttpRequest,
  PluginProcessRequest,
  PluginWriteResult,
  PluginWorkspaceFiles,
} from "./types";
import { binaryNetwork } from "./network";
import { managedConnections } from "./managed-connections";
import { protocolCall } from "./protocols/transport";
import { create as httpServices } from "./protocols/http";
import { create as oauthServices } from "./protocols/oauth";
import { create as imapServices } from "./protocols/imap";
import { create as pop3Services } from "./protocols/pop3";
import { create as outboxServices } from "./protocols/outbox";
import { create as formatsServices } from "./protocols/formats";
import { create as websocketServices } from "./protocols/websocket";
import { expose, invocationApi, type InvocationHost } from "./public-api";

export type PluginHostRequest = (
  request: Record<string, unknown>,
) => Promise<unknown>;

export function createPluginAi(
  request: (value: PluginAiRequest) => Promise<unknown>,
): PluginAi {
  return Object.freeze<PluginAi>({
    startChat: async (prompt) =>
      (await request({ kind: "startChat", prompt })) as PluginChatStart,
    prompt: async (prompt, options) =>
      (await request({
        kind: "prompt",
        prompt,
        ...(options === undefined ? {} : { options }),
      })) as string,
  });
}

const declaredErrors = new WeakMap<Error, string>();

export function declaredErrorCode(value: unknown) {
  return value instanceof Error ? declaredErrors.get(value) : undefined;
}

// Each closure belongs to one admitted invocation; no mutable ambient authority.
export function createInvocationContext(
  invocationId: string,
  signal: AbortSignal,
  request: PluginHostRequest,
  progress: (value: unknown) => void,
  errorCodes: ReadonlySet<string> = new Set(),
): InvocationHost {
  const call = <T>(value: Record<string, unknown>): Promise<T> => {
    signal.throwIfAborted();
    return request(value) as Promise<T>;
  };
  const files = <T = unknown>(area: string) =>
    Object.freeze({
      read: (path: string) =>
        call<{ text: string; revision: string }>({
          operation: "read",
          area,
          path,
        }),
      write: (path: string, text: string, expectedRevision: string | null) =>
        call<T>({
          operation: "write",
          area,
          path,
          text,
          expectedRevision,
        }),
    });
  return expose(invocationApi, {
    invocationId,
    signal,
    progress,
    errors: {
      create(code: string) {
        if (!errorCodes.has(code))
          throw new Error("plugins.invalidContributions");
        const error = new Error(code);
        declaredErrors.set(error, code);
        return error;
      },
    },
    ai: createPluginAi((request) => call({ operation: "ai", request })),
    files: {
      ...files<PluginWriteResult>("files"),
      edit: ({
        path,
        expectedRevision,
        edits,
      }: Parameters<PluginWorkspaceFiles["edit"]>[0]) =>
        call<PluginWriteResult>({
          operation: "edit",
          path,
          expectedRevision,
          edits,
        }),
      list: (query = {}) => call({ operation: "filesList", query }),
      search: (query: unknown) => call({ operation: "filesSearch", query }),
      readMany: (paths: string[]) =>
        call({ operation: "filesReadMany", paths }),
    },
    config: files("config"),
    deviceConfig: {
      read: (key: string) =>
        call<string | null>({ operation: "deviceConfigRead", key }),
    },
    data: files("data"),
    credentials: {
      get: (name: string) => call<string>({ operation: "credentialGet", name }),
      set: (name: string, value: string) =>
        call<void>({ operation: "credentialSet", name, value }),
      remove: (name: string) =>
        call<void>({ operation: "credentialRemove", name }),
    },
    process: {
      capability: () => call({ operation: "processCapability" }),
      run: (input: PluginProcessRequest) =>
        call({
          operation: "process",
          executable: input.executable,
          args: input.args ?? [],
          ...(input.timeoutMs === undefined
            ? {}
            : { timeoutMs: input.timeoutMs }),
        }),
    },
    documents: {
      fromFile: (path: string) => call({ operation: "documentFromFile", path }),
      fromHttp: (input: Pick<PluginHttpRequest, "url" | "headers">) =>
        call({
          operation: "documentFromHttp",
          url: input.url,
          headers: input.headers ?? {},
        }),
    },
    ...managedConnections(call, signal),
    ...httpServices(protocolCall("http", call)),
    ...oauthServices(protocolCall("oauth", call)),
    ...imapServices(protocolCall("imap", call)),
    ...pop3Services(protocolCall("pop3", call)),
    ...outboxServices(protocolCall("outbox", call)),
    ...formatsServices(protocolCall("formats", call)),
    ...websocketServices(protocolCall("websocket", call)),
    network: {
      ...binaryNetwork(call, signal),
      request: (input: PluginHttpRequest) =>
        call({
          operation: "http",
          url: input.url,
          method: input.method ?? "GET",
          ...(input.headers === undefined ? {} : { headers: input.headers }),
          ...(input.body === undefined ? {} : { body: input.body }),
        }),
    },
    dependencies: {
      invoke: (pluginId: string, exportName: string, args: unknown) =>
        call({ operation: "dependenciesInvoke", pluginId, exportName, args }),
    },
    gmail: {
      invoke: (name: string, args: unknown) =>
        call({ operation: "gmailInvoke", name, args }),
    },
    preview: {
      open: (request: unknown) => call({ operation: "previewOpen", request }),
      step: (request: unknown) => call({ operation: "previewStep", request }),
      close: () => call({ operation: "previewClose" }),
    },
  } satisfies InvocationHost);
}
