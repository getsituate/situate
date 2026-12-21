import components from "../ai/plugin-design/components.json" with { type: "json" };
import httpApi from "./protocols/http.json" with { type: "json" };
import oauthApi from "./protocols/oauth.json" with { type: "json" };
import imapApi from "./protocols/imap.json" with { type: "json" };
import pop3Api from "./protocols/pop3.json" with { type: "json" };
import mimeStreams from "./protocols/mime-stream.json" with { type: "json" };
import outboxApi from "./protocols/outbox.json" with { type: "json" };
import formatsApi from "./protocols/formats.json" with { type: "json" };
import websocketApi from "./protocols/websocket.json" with { type: "json" };
import type {
  PluginInvocationContext,
  PluginToolDescriptor,
  PluginUiHost,
} from "./types";

export type InvocationHost = PluginInvocationContext & {
  readonly gmail: { invoke(name: string, args: unknown): Promise<unknown> };
};

export interface CheckBindings {
  plugin: {
    tools: PluginToolDescriptor[];
    skills: readonly Readonly<{ path: string; text: string }>[];
    skill(path: string): string;
    invokeTool(name: string, args: unknown): Promise<unknown>;
    invokeExport(name: string, args: unknown): Promise<unknown>;
  };
  host: InvocationHost;
  preview: PluginInvocationContext["preview"];
  assert: {
    ok(value: unknown): void;
    equal(actual: unknown, expected: unknown): void;
  };
}

type Docs<T, Groups extends keyof T = never> = {
  [Key in keyof T]-?: Key extends Groups
    ? { summary: string; members: Docs<NonNullable<T[Key]>> }
    : Leaf;
};

type Leaf = string | { summary: string };
type Entry = Leaf | { summary: string; members: Registry };
interface Registry {
  readonly [name: string]: Entry;
}

const ai = {
  summary:
    "AI calls from a view action or a service invocation. Both calls reject during checks and previews.",
  members: {
    startChat:
      "Create a regular chat, submit its first message and open it through ordinary navigation. This call does not accept a placement. `started` confirms submission, not delivery or completion. After an uncertain handoff, inspect the retained chat before retrying.",
    prompt:
      "Return completed text without opening a chat or adding workspace context or tools. Omit options for the default chat model. Invalid or unavailable overrides reject without changing settings.",
  },
} as const;

const storageMembers = {
  read: "Read UTF-8 text and its revision from this store.",
  write:
    "Save text at the expected revision. Use null to create a new entry only. Conflicts do not overwrite existing data.",
} as const;

const preview = {
  summary:
    "Interact with a plugin preview in a check. Calls outside a check reject.",
  members: {
    open: "Mount the specified plugin view without changing the workspace layout.",
    step: "Read, click, fill or capture the mounted preview. Poll the resulting state after asynchronous actions rather than repeating an action.",
    close: "Close the preview owned by this invocation.",
  },
} as const;

export const viewApi = {
  ai,
  chat: {
    summary:
      "Open regular chat drafts from a user action in a view. Unavailable in checks and previews.",
    members: {
      openDraft:
        "Open an empty chat composer with removable, previewable text attachments and optional placement. Sending is up to the user. If placement fails, reopen the retained draft by conversationId rather than creating a duplicate. See the `service-host` guide for limits and examples.",
    },
  },
  themeApi: "Version of the workspace theme contract, when available.",
  themeVariables:
    "Names of CSS variables supported by the current workspace theme contract, when available.",
  localization: {
    summary: "Localize built-in interface messages and errors.",
    members: {
      text: "Translate a message key.",
      error: { summary: "Translate a host error for display." },
    },
  },
  vue: {
    summary: "Vue primitives backed by the application's Vue runtime.",
    members: {
      defineComponent: "Define a Vue component.",
      h: "Create a Vue virtual node.",
      ref: "Create a reactive value.",
      useId: "Create a component-scoped ID.",
      shallowRef:
        "Track replacement of a value without converting its contents.",
      reactive: "Create a reactive object.",
      computed: "Derive a reactive value.",
      readonly: "Expose a read-only reactive value.",
      watch: "Run a callback when a reactive source changes.",
      watchEffect: "Track reactive reads and rerun their effect.",
      onMounted: "Register a callback after mounting the component.",
      onUnmounted: "Register cleanup after unmounting the component.",
      onBeforeUnmount: "Register cleanup before unmounting the component.",
      nextTick: "Wait for the next Vue update.",
      compile: "Compile a template using the supplied Vue runtime.",
    },
  },
  ui: {
    summary:
      "Situate components. See `read_plugin_design` with resource `components` for their props, events and slots.",
    members: Object.fromEntries(
      Object.entries(components).map(([name, reference]) => [
        name,
        reference.purpose,
      ]),
    ) as { [Name in keyof typeof components]: string },
  },
  navigation: {
    summary: "Navigate to semantic destinations in the current workspace.",
    members: {
      open: "Open a view or show an existing chat.",
      reveal: "Resolve and open a content item in a registered view.",
    },
  },
  layout: {
    summary:
      "Change the current workspace layout from a user action. A successful result can supply an opaque pane handle.",
    members: {
      createTab: "Create and select a workspace tab.",
      switchTab: "Select the next or previous workspace tab.",
      splitPane: "Create a pane at the selected edge of the focused pane.",
      focusPane: "Focus an adjacent pane in the selected direction.",
      openInPane:
        "Open a registered view in a pane returned by an earlier call. An invalid or expired handle returns false.",
    },
  },
  actions: {
    summary:
      "Invoke plugin actions and read their effective keyboard shortcuts.",
    members: {
      shortcut: "Read the current shortcut for an action ID.",
      run: "Run a registered action by ID.",
      bind: "Provide the onClick and shortcut props for a shared button.",
    },
  },
  service: {
    summary: "Call this plugin's service exports.",
    members: { invoke: "Invoke an explicitly declared service export." },
  },
  dependencies: {
    summary: "Call or render public contributions from declared dependencies.",
    members: {
      invoke:
        "Invoke a required plugin's declared service export. On failure, inspect error.dependencyChain for the called exports and their declared codes. Never repeat a write if error.outcome is unknown or missing.",
      component:
        "Get a required plugin's declared Vue component in the view realm.",
    },
  },
} as const satisfies Docs<
  PluginUiHost,
  Exclude<keyof PluginUiHost, "themeApi" | "themeVariables">
>;

export const invocationApi = {
  errors: {
    summary: "Report a fixed, public reason for a service failure.",
    members: {
      create:
        "Throw the returned error. Declare the code in the service factory's errorCodes array (up to 64 unique codes, each matching [A-Za-z][A-Za-z0-9_-]{0,63}). Never include user data. Only the code crosses plugin boundaries, not the exception message. On older hosts without the pluginErrors factory flag, omit errorCodes and throw a regular error.",
    },
  },
  invocationId: "Identifier for the current host invocation.",
  signal:
    "AbortSignal for the current invocation. Do not retain it or its host for later work.",
  progress: "Report a serializable progress value for this invocation.",
  ai,
  files: {
    summary: "Operate on versioned workspace content.",
    members: {
      ...storageMembers,
      write:
        "Save text at the expected revision, or pass null to create. When change is present, use change.after and change.afterRevision, including assigned task IDs. Report any warning without repeating the write. Without change, no save was confirmed. Reconcile conflicts or uncertain failures before writing again.",
      edit: "Replace 1–100 unique, nonempty, non-overlapping matches in the original file at expectedRevision. The combined old and new text must fit in 1 MiB. Use change.after and change.afterRevision when present. Surface warnings; never retry an uncertain edit. On older hosts, check for edit before use.",
      list: "List visible regular workspace files with change tokens.",
      search:
        "List visible UTF-8 files containing a literal, case-sensitive query.",
      readMany:
        "Read a bounded batch of text files and revisions in the requested order.",
    },
  },
  deviceConfig: {
    summary:
      "Read this installation's settings for the declared deviceSetup version.",
    members: {
      read: "Read a non-secret string by key, or null for a missing key. During checks provide config fixtures at device/<key>; real device settings are unavailable.",
    },
  },
  config: {
    summary: "Access the plugin's versioned configuration store.",
    members: storageMembers,
  },
  data: {
    summary: "Access the plugin's versioned data store.",
    members: storageMembers,
  },
  credentials: {
    summary: "Access this plugin's device-local credentials.",
    members: {
      get: "Read a named credential.",
      set: "Save a named credential.",
      remove: "Delete a named credential.",
    },
  },
  process: {
    summary:
      "Access native process execution where supported. Checks use synthetic process fixtures.",
    members: {
      capability: "Report available execution and its platform constraints.",
      run: "Run an absolute executable with literal arguments and bounded output.",
    },
  },
  documents: {
    summary: "Read an original during a Library document-source invocation.",
    members: {
      fromFile: "Read an original file with desktop permissions.",
      fromHttp: "Read an original from an HTTP URL with supplied headers.",
    },
  },
  connections: {
    summary:
      "Keep a connection between calls to the same plugin service. Store only the lease in memory. It is not serializable and cannot outlive this plugin instance. Ordinary connections still end with the call.",
    members: {
      open: "Supply a stable account key and a callback that opens and returns one IMAP, POP3 or SMTP session, HTTP response, WebSocket or TCP/TLS socket. The callback receives the managed openers. Setup has 60 seconds. Keep at most 16 leases. idleTimeoutMs defaults to 300000 and accepts 1–1800000. Transport timeouts and server limits still apply.",
      resume:
        "In a later call with the same account, caller and execution mode, obtain a fresh handle to the existing transport. Only one invocation can use it at a time. Resume does not reconnect or replay a request. Discard an expired lease. Check the remote state before repeating an interrupted write.",
      release:
        "End the lease and close its transport. Use the same account key. This does not undo earlier changes or confirm a pending write.",
    },
  },
  ...httpApi,
  ...oauthApi,
  ...imapApi,
  ...pop3Api,
  ...outboxApi,
  mime: {
    ...outboxApi.mime,
    members: { ...outboxApi.mime.members, ...mimeStreams },
  },
  ...formatsApi,
  ...websocketApi,
  network: {
    summary:
      "Use HTTP or outbound sockets. To keep a socket for later calls, open it through context.connections. Open at most eight sockets at once. Each read or write is limited to 1 MiB. One read and one write may overlap. The default is 30 seconds to connect and 30 seconds without progress in each direction. Set timeoutMs (1–86400000) to limit total network time for a connect, upgrade, read or write instead. Discard the socket after a failed write or upgrade. Never automatically retry an uncertain write.\n\nChecks use exact synthetic responses, never live connections. For sockets, use TCP host:port or TLS host:port with status 200 and a JSON array encoded as text. Each step has one key. Use read or write for base64 bytes. Use waitForWrite with expected base64 bytes to let a read wait for a concurrent write. At the upgrade point, insert a tls step with the expected alpnProtocols, clientIdentity names and selected alpnProtocol. For direct TLS with ALPN or client authentication, put this step first.",
    members: {
      request: "Return the status and bounded text body of an HTTP request.",
      connectTcp:
        "Open a plaintext TCP stream. Prefer connectTls for encrypted connections. For STARTTLS, send the protocol command, read and validate the positive reply, then await startTls(options) with no pending I/O. It verifies the original host and returns the negotiated ALPN protocol or null. Never resume plaintext on failure. Read up to a positive integer number of bytes; a short read is not EOF. Only null means EOF. Await writes and close in finally. Repeated closes are safe.",
      connectTls:
        "Open a TLS stream with certificate and host verification from the start. Both connectTls and startTls accept alpnProtocols in preference order and clientIdentity naming two device credentials: the PEM certificate chain (leaf first) and unencrypted PEM private key. Check socket.alpnProtocol (null if none) before sending application data. Read up to a positive integer number of bytes; only null means EOF. Await writes and close in finally. Repeated closes are safe.",
    },
  },
  dependencies: {
    summary: "Call required plugin services.",
    members: {
      invoke:
        "Invoke an explicitly declared export of a required plugin. A rejected call may include error.dependencyChain, up to eight entries from caller to origin with pluginId, exportName and optional declared code. The last entry marks skipped calls with intermediateCallsOmitted. The host sets error.outcome for the call, not your earlier actions. Never retry a write with unknown or missing outcome.",
    },
  },
  gmail: {
    summary: "Reserved for the bundled Gmail and Google connection plugins.",
    members: {
      invoke:
        "Call an operation allowed by the bundled connection plugin's manifest.",
    },
  },
  preview,
} as const satisfies Docs<
  InvocationHost,
  Exclude<keyof InvocationHost, "invocationId" | "signal" | "progress">
>;

export const checkApi = {
  plugin: {
    summary:
      "Inspect and exercise the captured plugin under synthetic fixtures.",
    members: {
      tools: "Read tool descriptors from the captured plugin revision.",
      skills: "Read the captured skill paths and text.",
      skill: "Read a captured skill by its exact path.",
      invokeTool: "Call a captured tool by its local name.",
      invokeExport: "Call a captured service export by name.",
    },
  },
  host: "The invocation host with synthetic resources. See the service SDK reference.",
  preview:
    "The same preview object as host.preview. See the service SDK reference for its methods.",
  assert: {
    summary:
      "Verify check outcomes. A caught assertion failure still fails the check.",
    members: {
      ok: "Require a truthy value.",
      equal: "Compare two values structurally.",
    },
  },
} as const satisfies Docs<
  CheckBindings,
  Exclude<keyof CheckBindings, "host" | "preview">
>;

export function expose<T extends object, Entries extends Registry>(
  registry: Entries,
  implementation: T,
): Pick<T, Extract<keyof T, keyof Entries>> {
  const source = implementation as Record<string, unknown>;
  return Object.freeze(
    Object.fromEntries(
      Object.entries(registry).flatMap(([name, entry]) => {
        if (!Object.hasOwn(source, name)) return [];
        const value = source[name];
        return [
          [
            name,
            typeof entry === "string" ||
            !("members" in entry) ||
            value === null ||
            typeof value !== "object"
              ? value
              : expose(entry.members, value as object),
          ],
        ];
      }),
    ),
  ) as Pick<T, Extract<keyof T, keyof Entries>>;
}
