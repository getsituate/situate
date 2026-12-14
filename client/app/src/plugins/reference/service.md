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

## `context.http`

HTTP(S) and DAV. Use a URL without credentials or fragment (8192 bytes max), up to 32 request headers (16 KiB total), and HTTPS for secrets. Do not set host, framing, proxy, upgrade or method override headers. Response headers use lowercase names and arrays of values (64 KiB total). Inspect status, including 3xx and errors. Only GET and HEAD without OAuth support followSameOrigin: true (up to five redirects; off by default). Up to eight open transfers per invocation. Live requests allow 30 seconds to connect and 30 seconds without progress during I/O. For OAuth, pass auth: {type: 'oauth', connection: 'account'} instead of an Authorization header. The host checks the target and supplies the token without exposing it to the plugin. OAuth requires HTTPS and identity encoding; omit Cookie, Authorization and Accept-Encoding. No retries. If a write fails, verify the remote state before trying again. Checks never go live: use responses['HTTP METHOD URL'] = {status: 200, body: JSON.stringify({headers: {'ETag': ['v1']}, bodyBase64: 'b2s='})}. Use the exact input URL, uppercase method and standard padded Base64 for all bodies (empty: ''). Headers are optional. Provide each redirect target at its resolved URL.

- `context.http.request`

  ```text
  (input: HttpOptions) => Promise<HttpResponse>
  ```

  GET is the default. Omit body for GET and HEAD. Send UTF-8 text, a Uint8Array or an async iterable of nonempty Uint8Array chunks. Set Content-Type when needed. Streams and bodies over 1 MiB require a write method and cannot follow redirects. They have no total size limit. Direct upload (default) sends as the source yields data. Use uploadMode: 'staged' to buffer on temporary disk before sending, for example to validate the entire source or supply Content-Length. Custom iterators must yield within 30 seconds per pull. Pass SDK streams directly to use their transport progress deadlines. A direct upload can stop early on a server response. Cancellation or failure cannot undo bytes already sent. Inspect status and ok (200–299). Consume the response once: iterate body for arbitrary sizes, or await bytes(), text() (UTF-8) or json() for up to 1 MiB. Breaking iteration closes the body. Await close() to discard an unread body or cancel a pending read. Repeated close() calls are safe. Invocation end closes remaining transfers.

## `context.oauth`

Register a public native OAuth 2.0 client with the provider. Supply its clientId, 1–64 scopes and trusted HTTPS endpoints without queries, fragments or credentials. No discovery, client secrets or pasted tokens. Set resourceOrigin to the trusted API origin, e.g. https://api.example. Keep the entire client configuration, including scope order, unchanged for a connection (1–110 ASCII letters, digits, dots, underscores or hyphens; not . or ..). Use a separate connection per account. After sign-in, call context.http.request({auth:{type:"oauth", connection:client.connection}, url}) with an absolute HTTPS URL on resourceOrigin. Situate refreshes expired tokens via tokenUrl before sending the request. If the refresh outcome is uncertain, revoke or remove the connection and sign in again. Check the outcome of an interrupted write before retrying. Tokens stay in this plugin's device-local credentials. To use OAuth for mail, specify up to 16 trusted mailServers before sign-in. Each must match the protocol, host (including case), port and TLS mode exactly. Omit mailServers to deny mail access. The stored client configuration and tokens together must fit in 16 KiB. Token responses must be JSON with access_token, token_type Bearer, positive integer expires_in in seconds, optional refresh_token and, if present, the requested scope set. Checks use only responses keyed by the exact normalized HTTPS URL, each {status: number, body: string}; encode JSON as text. Missing fixtures fail. No live fallback, redirects or automatic request retries.

- `context.oauth.authorize`

  ```text
  (client: OAuthClient) => Promise<true>
  ```

  From a user action on desktop, open authorizationUrl in the system browser and wait up to five minutes for sign-in. Register http://127.0.0.1:<dynamic port>/callback and enable authorization code with S256 PKCE. For providers returning iss, set issuer to its exact HTTPS value. Different authorization and token origins require iss. The connection must be empty. Checks skip the browser and loopback listener and use the tokenUrl fixture, e.g. {status:200,body:'{"access_token":"synthetic-access","token_type":"Bearer","expires_in":3600}' }.

- `context.oauth.beginDevice`

  ```text
  (client: OAuthClient) => Promise<OAuthDevicePrompt>
  ```

  From a user action, start device authorization on an empty connection using deviceUrl. Use this flow on iOS. Show verificationUrl and userCode to the user. Keep attempt in memory for the next foreground call. expiresIn is in seconds, at most 300. Checks need a deviceUrl fixture with status 200 and JSON text containing device_code, user_code, verification_uri, expires_in and optional interval in seconds.

- `context.oauth.finishDevice`

  ```text
  (attempt: string) => Promise<true>
  ```

  After the user visits verificationUrl and enters userCode, pass attempt once from the same plugin installation and workspace. Poll tokenUrl until approval, denial or expiry. Checks read one final tokenUrl fixture without waiting. After an interrupted or failed finish, start a new attempt.

- `context.oauth.cancelDevice`

  ```text
  (attempt: string) => Promise<true>
  ```

  Discard a pending attempt before calling finishDevice. Pending attempts also expire automatically and end when the workspace closes. Cancel an active finish through its invocation instead.

- `context.oauth.revoke`

  ```text
  (client: OAuthClient) => Promise<true>
  ```

  Post the refresh token, or the access token if no refresh token exists, to revocationUrl. Remove local credentials only after HTTP 200. Provider policy determines whether related tokens are invalidated. Checks need a revocationUrl fixture.

- `context.oauth.remove`

  ```text
  (client: OAuthClient) => Promise<true>
  ```

  Delete this connection's local credentials without contacting the provider. This does not revoke access at the provider.

## `context.imap`

Read IMAP mail over verified TLS or mandatory STARTTLS. Use a host name, port, username and device-local credential key, never the secret. Password authentication is the default. Use xoauth2 for a separately managed bearer token. For auth: 'oauth', credential is the connection name from context.oauth. Include the exact IMAP server in mailServers when signing in, including for synthetic sign-in during checks. Use printable ASCII for mailbox names and search strings (1–1024 bytes each).

- `context.imap.connect`

  ```text
  (connection: ImapConnection) => Promise<ImapSession>
  ```

  Open one authenticated session. Await one operation at a time and call await session.close() in finally. Up to two sessions can stay open. Each setup step, wait for I/O and idle session expires after 60 seconds. No automatic retries. Each protocol phase allows 2 MiB and 2048 responses, at most 1088 KiB per response.

Use session.listMailboxes() for up to 512 mailboxes with attributes. Pass names unchanged (IMAP modified UTF-7). Iterate with for await (const message of session.search({ mailbox: 'INBOX', unseen: true })) to read highest UIDs first. Optional subject, from and unseen filters combine by AND. A positive integer limit stops after that many matches; omit it for all matches. Each search covers the mailbox at opening, excluding later arrivals. An expunge invalidates the search.

Inside the loop, await session.fetchMetadata(message) for flags, byte size and RFC 3339 internal date, or iterate session.fetchRaw(message) for MIME bytes in blocks of up to 512 KiB. Neither marks mail read. Finish or break the raw loop before fetching another message. Finish or break the search before changing mailboxes or starting another search. Keep the mailbox, uidValidity and uid together for this account. Discard partial data on failure. If UIDVALIDITY changes, search again in a new session.

Checks: set responses["imap.connect"] = {status: 200, body: "<post-authentication replies in call order>"}. Other statuses fail. For listMailboxes append "* LIST () NIL INBOX\r\nL OK done\r\n". For each search or a fetch that selects a different or first mailbox append "* 4 EXISTS\r\n* OK [UIDVALIDITY 7] valid\r\nE OK [READ-ONLY] done\r\n". For each search window (up to 4096 positions) append "* SEARCH 42\r\nS OK done\r\n". For fetchMetadata append "* 1 FETCH (UID 42 FLAGS () RFC822.SIZE 3 INTERNALDATE \"17-Jul-2025 15:10:22 +0200\")\r\nF OK done\r\n". For fetchRaw append "* 1 FETCH (UID 42 RFC822.SIZE 3 BODY[]<0> {3}\r\nabc)\r\nF OK done\r\n". Count literal lengths and subsequent offsets in bytes. No reply is needed for close.

## `context.mime`

Create and read EML messages locally, including during checks. ByteSource accepts a Uint8Array or an async iterable of nonempty Uint8Array chunks.

- `context.mime.compose`

  ```text
  (draft: MimeDraft) => ByteStream
  ```

  Return a single-use EML byte stream with Date, Message-ID and encoded headers. Supply from, at least one to mailbox, subject and text or html. Supply both for multipart/alternative. Each body accepts a string or UTF-8 bytes. Use bare ASCII addresses with optional display names and at most 100 recipients including cc. Header values must not contain controls. UTF-8 byte limits: subject 512, name 256, filename 200. Supply attachments as an array or async iterable. Each needs a simple filename, a media type without parameters (not multipart or message) and raw bytes. Pass the stream directly to smtp.send as raw. Stopping iteration closes the active source.

- `context.mime.parse`

  ```text
  (raw: ByteSource) => Promise<MimeMessage>
  ```

  Decode up to 1 MiB of EML into mailboxes, subject, text, html and binary attachments. Use parseStream for larger messages. Missing body formats and subject are null; unnamed files have an empty filename. Treat all output as untrusted: do not render HTML or use filenames as paths. Limits: 64 KiB of top-level headers, 1024 headers, 128 parts, 32 attachments, 12 nesting levels and 100 mailboxes per returned address list. Damaged MIME structure or decoding errors can reject the message.

- `context.mime.parseStream`

  ```text
  (raw: ByteSource) => AsyncIterable<MimeStreamEvent>
  ```

  Read CRLF-delimited EML from a Uint8Array or an async iterable of nonempty byte chunks. Each part starts with headers (depth 0 for the message) and ends with end at the same depth. For multipart messages, the parser emits nested parts and skips preambles and epilogues. For each leaf, it decodes Base64 and quoted-printable and preserves 7bit, 8bit and binary data. Quoted-printable lines may contain up to 998 encoded bytes. Other transfer encodings fail. Header names are lowercase; values are unfolded UTF-8 without encoded-word or parameter decoding. Treat headers, filenames and bodies as untrusted. Limits per header block: 64 KiB, 1024 fields, 998 bytes per line. Supports 12 multipart levels. Only successful completion confirms the full stream parsed; stopping early closes the source.

## `context.smtp`

Submit one message to an authenticated SMTP server using verified implicit TLS (tls) or required STARTTLS (starttls). Use a bare host and explicit port. credential names a device-local plugin credential: a password by default or a bearer token for auth: 'xoauth2'. For auth: 'oauth', set credential to the context.oauth connection name and include this exact SMTP server in mailServers at sign-in. Never pass a secret directly.

- `context.smtp.send`

  ```text
  (submission: SmtpSubmission) => Promise<void>
  ```

  Supply raw EML as a Uint8Array or an async iterable of nonempty Uint8Array chunks. Use CRLF, lines up to 998 bytes and top-level headers up to 64 KiB. Omit NUL, Bcc and Resent-Bcc. Supply a separate envelope with bare ASCII from and 1–100 to addresses, including blind copies. Situate stages the message in a private temporary file before contacting the server. An iterator error discards it. Keep at most four submissions open per invocation. Custom iterators must yield within 30 seconds per pull. Staging expires after 60 seconds of inactivity, excluding pending SDK reads. Available disk space and server limits apply. Resolves on server acceptance, not delivery. On a delivery error, outcome 'failed' means the server did not accept the message. With outcome 'unknown', check the sent mail before trying again. Never retry automatically after uncertainty, interruption or timeout. Checks with auth: 'oauth' require a synthetic sign-in for the same server. Other checks skip credentials. Use only responses['smtps://host:port'] for tls or responses['smtp+starttls://host:port'] for starttls, matching the supplied host and port exactly. Use {status:250,body:''} for acceptance, 400–599 for rejection, or 354 for a lost final reply. The body is ignored. Missing fixtures fail without connecting.

## `context.xml`

Read and write one XML element locally, including during checks. Limit: 1 MiB UTF-8, 24 levels, 128 attributes per element. Expanded names and document size are bounded separately.

- `context.xml.parse`

  ```text
  (source: string) => Promise<XmlElement>
  ```

  Pass XML text, for example an HTTP response body. Names are local names; namespace is the URI, not a prefix. Children preserve text and element order. CDATA becomes text; comments and processing instructions are omitted. DTDs and external entities are rejected.

- `context.xml.stringify`

  ```text
  (root: XmlElement) => Promise<string>
  ```

  Pass a root such as {name: 'propfind', namespace: 'DAV:'}. Supply namespace URIs on each qualified element and attribute, not xmlns attributes. Prefixes are generated and text is escaped. Names are limited to 1024 bytes and attribute values to 8192 bytes.

## `context.icalendar`

Read and write one VCALENDAR with VERSION:2.0 locally, including during checks. Limit: 1 MiB UTF-8, 16,384 unfolded lines, 256 parameter values per line and 24 component levels. Checks structure, not event semantics.

- `context.icalendar.parse`

  ```text
  (source: string) => Promise<ICalendarComponent>
  ```

  Pass iCalendar text. Each component has a name and optional properties and components. Names are uppercase. Parameters are ordered {name, values} entries. VTIMEZONE, TZID and recurrence rules remain data; occurrences are not expanded.

- `context.icalendar.stringify`

  ```text
  (document: ICalendarComponent) => Promise<string>
  ```

  Pass the component tree, including VERSION. Use plain text for SUMMARY, DESCRIPTION, LOCATION, COMMENT, CONTACT and TZNAME. Keep dates, RRULE, lists, structured and unknown values in wire syntax. X- properties with VALUE=TEXT use plain text. Output uses CRLF and folds at 75 bytes.

## `context.vcard`

Read and write one VCARD with VERSION:3.0 or VERSION:4.0 locally, including during checks. Limit: 1 MiB UTF-8, 16,384 unfolded lines and 256 parameter values per line. Checks structure, not contact semantics.

- `context.vcard.parse`

  ```text
  (source: string) => Promise<VCardDocument>
  ```

  Pass vCard text. Properties retain order, repetitions, optional group and parameters as {name, values} entries. Names and groups are uppercase. Folded lines are joined before decoding.

- `context.vcard.stringify`

  ```text
  (document: VCardDocument) => Promise<string>
  ```

  Pass {name: 'VCARD', properties: [...]} including VERSION. Use plain text for FN, NOTE, TITLE and ROLE. Keep structured fields such as N and ADR, lists and unknown values in wire syntax. X- properties with VALUE=TEXT use plain text. Output uses CRLF and folds at 75 bytes.

## `context.websocket`

Await each operation before starting the next. Keep up to 8 sockets open per invocation. Closing a socket frees its slot. Allow 15 seconds to open a connection and 15 seconds without progress while sending or receiving. A timeout or transport failure drops the socket; a send may already have reached the peer. No redirects, retries or background reconnects. Checks use responses keyed by the exact URL, never live connections. Use status 101 and a body string of at most 262144 UTF-8 bytes containing a JSON array such as [{"send":{"text":"hi"}},{"receive":{"dataBase64":"AP8="}}]. Each step requires exactly one text or dataBase64 field (standard padded Base64). Steps run in order; a mismatch fails the operation. Other statuses simulate connection failure.

- `context.websocket.connect`

  ```text
  (url: string, options?: { maxMessageBytes: number; }) => Promise<WebSocketConnection>
  ```

  Connect to a wss:// URL (or ws:// with a literal loopback IP). URLs are limited to 2048 bytes and must omit credentials and fragments. The socket lasts only for this invocation. Set options.maxMessageBytes to limit sent and assembled incoming messages to 1–1048576 bytes (default 65536, UTF-8 for text). Use await socket.send(message) for a string or Uint8Array. Completion does not confirm delivery. Await socket.receive() for one string or Uint8Array, or null when the peer closes or the check script ends. Each receive handles up to 16 ping or pong frames before a message. You can also use for await (const message of socket); breaking the loop closes the socket. Await socket.close() to send a close frame and release the socket without waiting for the peer. Repeated calls share the result. In checks, closing with unused steps fails.

## `context.network`

Use HTTP or outbound sockets only during this service invocation. Checks use exact synthetic responses, never live connections. Use at most eight sockets per invocation. Each socket read or write is limited to 1 MiB. Await each operation before starting the next. Allow 30 seconds to connect and 30 seconds without progress during socket I/O. Discard the socket after a failed write. Never automatically retry an uncertain write.

- `context.network.request`

  ```text
  (request: PluginHttpRequest) => Promise<{ status: number; body: string; }>
  ```

  Return the status and bounded text body of an HTTP request.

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

interface HttpOptions {
  url: string;
  method?: HttpMethod;
  headers?: Record<string, string>;
  followSameOrigin?: boolean;
  auth?: { type: "oauth"; connection: string };
  body?: string | ByteSource;
  uploadMode?: "direct" | "staged";
}

interface HttpResponse {
  readonly status: number;
  readonly ok: boolean;
  readonly headers: Record<string, string[]>;
  readonly body: ByteStream;
  text(): Promise<string>;
  bytes(): Promise<Uint8Array>;
  json(): Promise<unknown>;
  close(): Promise<void>;
}

interface OAuthClient {
  connection: string;
  clientId: string;
  scopes: readonly string[];
  resourceOrigin: string;
  tokenUrl: string;
  authorizationUrl?: string;
  issuer?: string;
  deviceUrl?: string;
  revocationUrl?: string;
  mailServers?: readonly {
    protocol: "imap" | "smtp";
    host: string;
    port: number;
    security: "tls" | "starttls";
  }[];
}

interface OAuthDevicePrompt {
  attempt: string;
  userCode: string;
  verificationUrl: string;
  expiresIn: number;
}

interface ImapConnection {
  host: string;
  port: number;
  security: "tls" | "starttls";
  username: string;
  credential: string;
  auth?: "password" | "xoauth2" | "oauth";
}

interface ImapSession {
  listMailboxes(): Promise<ImapMailbox[]>;
  search(query: ImapQuery): AsyncIterable<ImapMessage>;
  fetchMetadata(message: ImapMessage): Promise<ImapMetadata>;
  fetchRaw(message: ImapMessage): ByteStream;
  close(): Promise<void>;
}

type ByteSource = Uint8Array | ByteStream;

interface MimeDraft {
  readonly from: MimeMailbox;
  readonly to: readonly MimeMailbox[];
  readonly cc?: readonly MimeMailbox[];
  readonly replyTo?: MimeMailbox;
  readonly subject: string;
  readonly text?: string | ByteSource;
  readonly html?: string | ByteSource;
  readonly attachments?:
    readonly MimeDraftAttachment[] | AsyncIterable<MimeDraftAttachment>;
}

type ByteStream = AsyncIterable<Uint8Array>;

interface MimeMessage {
  readonly from: readonly MimeMailbox[];
  readonly to: readonly MimeMailbox[];
  readonly cc: readonly MimeMailbox[];
  readonly replyTo: readonly MimeMailbox[];
  readonly subject: string | null;
  readonly text: string | null;
  readonly html: string | null;
  readonly attachments: readonly MimeAttachment[];
}

type MimeStreamEvent =
  | {
      readonly type: "headers";
      readonly depth: number;
      readonly headers: readonly MimeStreamHeader[];
    }
  | {
      readonly type: "data";
      readonly depth: number;
      readonly bytes: Uint8Array;
    }
  | { readonly type: "end"; readonly depth: number };

interface SmtpSubmission {
  readonly host: string;
  readonly port: number;
  readonly security: "tls" | "starttls";
  readonly username: string;
  readonly credential: string;
  readonly auth?: "password" | "xoauth2" | "oauth";
  readonly envelope: { readonly from: string; readonly to: readonly string[] };
  readonly raw: ByteSource;
}

interface XmlElement {
  name: string;
  namespace?: string;
  attributes?: XmlAttribute[];
  children?: (XmlElement | string)[];
}

interface ICalendarComponent {
  name: string;
  properties?: FormatProperty[];
  components?: ICalendarComponent[];
}

interface VCardDocument {
  name: "VCARD";
  properties: FormatProperty[];
}

interface WebSocketConnection extends AsyncIterable<
  string | Uint8Array
> {
  send(message: string | Uint8Array): Promise<void>;
  receive(): Promise<string | Uint8Array | null>;
  close(): Promise<void>;
}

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

type HttpMethod =
  "GET" | "HEAD" | "OPTIONS" | "PROPFIND" | "REPORT" | HttpWriteMethod;

interface ImapMailbox {
  name: string;
  attributes: string[];
}

interface ImapQuery {
  mailbox: string;
  unseen?: boolean;
  subject?: string;
  from?: string;
  limit?: number;
}

interface ImapMessage {
  mailbox: string;
  uidValidity: number;
  uid: number;
}

interface ImapMetadata {
  size: number;
  internalDate: string;
  flags: string[];
}

interface MimeMailbox {
  readonly address: string;
  readonly name?: string;
}

interface MimeDraftAttachment {
  readonly filename: string;
  readonly contentType: string;
  readonly bytes: ByteSource;
}

interface MimeAttachment extends MimeDraftAttachment {
  readonly bytes: Uint8Array;
}

interface MimeStreamHeader {
  readonly name: string;
  readonly value: string;
}

interface XmlAttribute {
  name: string;
  namespace?: string;
  value: string;
}

interface FormatProperty {
  name: string;
  group?: string;
  parameters?: FormatParameter[];
  value: string;
}

interface PluginCommandOutput {
  text: string;
  capturedBytes: number;
  totalBytes: number;
  truncated: boolean;
  incomplete: boolean;
}

type HttpWriteMethod =
  | "POST"
  | "PUT"
  | "PATCH"
  | "DELETE"
  | "PROPPATCH"
  | "MKCOL"
  | "MKCALENDAR"
  | "COPY"
  | "MOVE"
  | "LOCK"
  | "UNLOCK";

interface FormatParameter {
  name: string;
  values: string[];
}
```
