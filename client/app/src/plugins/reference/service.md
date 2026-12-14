# Plugin service SDK

- `context.invocationId`

  ```text
  string
  ```

  Identifier for the current host invocation.

- `context.signal`

  ```text
  AbortSignal
  ```

  AbortSignal for the current invocation. Do not retain it or its host for later work.

- `context.progress`

  ```text
  (value: unknown) => void
  ```

  Report a serializable progress value for this invocation.

## `context.ai`

AI calls from a view action or a service invocation. Both calls reject during checks and previews.

- `context.ai.startChat`

  ```text
  (prompt: string) => Promise<PluginChatStart>
  ```

  Create a regular chat, submit its first message and open it through ordinary navigation. This call does not accept a placement. `started` confirms submission, not delivery or completion. After an uncertain handoff, inspect the retained chat before retrying.

- `context.ai.prompt`

  ```text
  (prompt: string, options?: PluginPromptOptions) => Promise<string>
  ```

  Return completed text without opening a chat or adding workspace context or tools. Omit options for the default chat model. Invalid or unavailable overrides reject without changing settings.

## `context.files`

Operate on versioned workspace content.

- `context.files.read`

  ```text
  (path: string) => Promise<{ text: string; revision: string; }>
  ```

  Read UTF-8 text and its revision from this store.

- `context.files.write`

  ```text
  (path: string, text: string, expectedRevision: string | null) => Promise<unknown>
  ```

  Save text at the expected revision. Use null to create a new entry only. Conflicts do not overwrite existing data.

- `context.files.list`

  ```text
  (query?: PluginFileQuery) => Promise<PluginFileEntry[]>
  ```

  List visible regular workspace files with change tokens.

- `context.files.search`

  ```text
  (query: PluginFileQuery & { text: string; }) => Promise<PluginFileEntry[]>
  ```

  List visible UTF-8 files containing a literal, case-sensitive query.

- `context.files.readMany`

  ```text
  (paths: string[]) => Promise<{ path: string; text: string; revision: string; }[]>
  ```

  Read a bounded batch of text files and revisions in the requested order.

## `context.config`

Access the plugin's versioned configuration store.

- `context.config.read`

  ```text
  (path: string) => Promise<{ text: string; revision: string; }>
  ```

  Read UTF-8 text and its revision from this store.

- `context.config.write`

  ```text
  (path: string, text: string, expectedRevision: string | null) => Promise<unknown>
  ```

  Save text at the expected revision. Use null to create a new entry only. Conflicts do not overwrite existing data.

## `context.data`

Access the plugin's versioned data store.

- `context.data.read`

  ```text
  (path: string) => Promise<{ text: string; revision: string; }>
  ```

  Read UTF-8 text and its revision from this store.

- `context.data.write`

  ```text
  (path: string, text: string, expectedRevision: string | null) => Promise<unknown>
  ```

  Save text at the expected revision. Use null to create a new entry only. Conflicts do not overwrite existing data.

## `context.credentials`

Access this plugin's device-local credentials.

- `context.credentials.get`

  ```text
  (name: string) => Promise<string>
  ```

  Read a named credential.

- `context.credentials.set`

  ```text
  (name: string, value: string) => Promise<void>
  ```

  Save a named credential.

- `context.credentials.remove`

  ```text
  (name: string) => Promise<void>
  ```

  Delete a named credential.

## `context.process`

Access native process execution where supported. Checks use synthetic process fixtures.

- `context.process.capability`

  ```text
  () => Promise<PluginProcessCapability>
  ```

  Report available execution and its platform constraints.

- `context.process.run`

  ```text
  (request: PluginProcessRequest) => Promise<PluginProcessReply>
  ```

  Run an absolute executable with literal arguments and bounded output.

## `context.documents`

Read an original during a Library document-source invocation.

- `context.documents.fromFile`

  ```text
  (path: string) => Promise<PluginDocumentOriginal>
  ```

  Read an original file with desktop permissions.

- `context.documents.fromHttp`

  ```text
  (request: Pick<PluginHttpRequest, "url" | "headers">) => Promise<PluginDocumentOriginal>
  ```

  Read an original from an HTTP URL with supplied headers.

## `context.network`

Use HTTP or outbound sockets only during this service invocation. Checks use exact synthetic responses, never live connections. Use at most eight sockets per invocation. Each binary body, read or write is limited to 1 MiB. Await each operation before starting the next. Network I/O times out after 30 seconds per operation. Discard the socket after a failed write. Never automatically retry an uncertain write.

- `context.network.request`

  ```text
  (request: PluginHttpRequest) => Promise<{ status: number; body: string; }>
  ```

  Return the status and bounded text body of an HTTP request.

- `context.network.requestBytes`

  ```text
  (request: PluginHttpBytesRequest) => Promise<{ status: number; body: Uint8Array; }>
  ```

  Send and receive Uint8Array bodies without text conversion. The default method is GET.

- `context.network.connectTcp`

  ```text
  (address: PluginSocketAddress) => Promise<PluginSocket>
  ```

  Open a plaintext TCP stream. Use connectTls for encrypted connections. Read up to a positive integer number of bytes; a short read is not EOF. Only null means EOF. Await writes and close in finally. Repeated closes are safe.

- `context.network.connectTls`

  ```text
  (address: PluginSocketAddress) => Promise<PluginSocket>
  ```

  Open a TLS stream with certificate and host verification from the start. Read up to a positive integer number of bytes; only null means EOF. Await writes and close in finally. Repeated closes are safe.

## `context.dependencies`

Call required plugin services.

- `context.dependencies.invoke`

  ```text
  (pluginId: string, exportName: string, args: unknown) => Promise<unknown>
  ```

  Invoke an explicitly declared export of a required plugin.

## `context.gmail`

Reserved for the bundled Gmail and Google connection plugins.

- `context.gmail.invoke`

  ```text
  (name: string, args: unknown) => Promise<unknown>
  ```

  Call an operation allowed by the bundled connection plugin's manifest.

## `context.preview`

Interact with a plugin preview in a check. Calls outside a check reject.

- `context.preview.open`

  ```text
  (request: { viewId: string; }) => Promise<true>
  ```

  Mount the specified plugin view without changing the workspace layout.

- `context.preview.step`

  ```text
  (request: { action: "read"; selector?: string; } | { action: "click"; selector: string; } | { action: "fill"; selector: string; value: string; } | { action: "capture"; }) => Promise<string | true | { captured: true; mimeType: "image/png"; }>
  ```

  Read, click, fill or capture the mounted preview. Poll the resulting state after asynchronous actions rather than repeating an action.

- `context.preview.close`

  ```text
  () => Promise<true>
  ```

  Close the preview owned by this invocation.

## Request and result types

```text
interface PluginChatStart {
  conversationId: string;
  started: boolean;
  opened: boolean;
  error?: string;
}

interface PluginPromptOptions {
  model?: string;
  connectionId?: string;
}

interface PluginFileQuery {
  roots?: string[];
  extensions?: string[];
}

interface PluginFileEntry {
  path: string;
  changeToken: string;
}

interface PluginProcessCapability {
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

interface PluginProcessRequest {
  executable: string;
  args?: string[];
  timeoutMs?: number;
}

interface PluginProcessReply {
  isError: boolean;
  commandResult: { Ok: PluginCommandResult } | { Err: PluginShellError };
  beforeHistoryRevision: string | null;
  afterHistoryRevision: string | null;
  reconciliationError: string | null;
  attribution: "uncertainExternalChangesMayCoexist";
}

type PluginDocumentOriginal = {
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

interface PluginHttpRequest {
  url: string;
  method?: "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE";
  headers?: Record<string, string>;
  body?: string;
}

type PluginHttpBytesRequest = Omit<PluginHttpRequest, "body"> & {
  body?: Uint8Array;
};

interface PluginSocketAddress {
  host: string;
  port: number;
}

interface PluginSocket {
  read(maxBytes: number): Promise<Uint8Array | null>;
  write(bytes: Uint8Array): Promise<void>;
  close(): Promise<void>;
}

interface PluginCommandResult {
  outcome: "exited" | "cancelled" | "timedOut";
  exitCode: number | null;
  signal: number | null;
  stdout: PluginCommandOutput;
  stderr: PluginCommandOutput;
}

type PluginShellError =
  "unavailable" | "invalidRequest" | "spawnFailed" | "waitFailed";

interface PluginCommandOutput {
  text: string;
  capturedBytes: number;
  totalBytes: number;
  truncated: boolean;
  incomplete: boolean;
}
```
