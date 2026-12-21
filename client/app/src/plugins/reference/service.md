# Plugin service SDK

## `context.errors`

Report a fixed, public reason for a service failure.

- `context.errors.create`

  ```text
  (code: string) => Error
  ```

  Throw the returned error. Declare the code in the service factory's errorCodes array (up to 64 unique codes, each matching [A-Za-z][A-Za-z0-9_-]{0,63}). Never include user data. Only the code crosses plugin boundaries, not the exception message. On older hosts without the pluginErrors factory flag, omit errorCodes and throw a regular error.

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
  (path: string, text: string, expectedRevision: string | null) => Promise<PluginWriteResult>
  ```

  Save text at the expected revision, or pass null to create. When change is present, use change.after and change.afterRevision, including assigned task IDs. Report any warning without repeating the write. Without change, no save was confirmed. Reconcile conflicts or uncertain failures before writing again.

- `context.files.edit`

  ```text
  (input: { path: string; expectedRevision: string; edits: { oldText: string; newText: string; }[]; }) => Promise<PluginWriteResult>
  ```

  Replace 1–100 unique, nonempty, non-overlapping matches in the original file at expectedRevision. The combined old and new text must fit in 1 MiB. Use change.after and change.afterRevision when present. Surface warnings; never retry an uncertain edit. On older hosts, check for edit before use.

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

## `context.deviceConfig`

Read this installation's settings for the declared deviceSetup version.

- `context.deviceConfig.read`

  ```text
  (key: string) => Promise<string | null>
  ```

  Read a non-secret string by key, or null for a missing key. During checks provide config fixtures at device/<key>; real device settings are unavailable.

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

## `context.connections`

Keep a connection between calls to the same plugin service. Store only the lease in memory. It is not serializable and cannot outlive this plugin instance. Ordinary connections still end with the call.

- `context.connections.open`

  ```text
  <T extends Connection>({ account, idleTimeoutMs }: ConnectionOptions, connect: (services: ConnectionOpeners) => Promise<T>) => Promise<{ lease: ConnectionLease<T>; connection: T; }>
  ```

  Supply a stable account key and a callback that opens and returns one IMAP, POP3 or SMTP session, HTTP response, WebSocket or TCP/TLS socket. The callback receives the managed openers. Setup has 60 seconds. Keep at most 16 leases. idleTimeoutMs defaults to 300000 and accepts 1–1800000. Transport timeouts and server limits still apply.

- `context.connections.resume`

  ```text
  <T extends Connection>(lease: ConnectionLease<T>, account: string) => Promise<T>
  ```

  In a later call with the same account, caller and execution mode, obtain a fresh handle to the existing transport. Only one invocation can use it at a time. Resume does not reconnect or replay a request. Discard an expired lease. Check the remote state before repeating an interrupted write.

- `context.connections.release`

  ```text
  (lease: ConnectionLease<Connection>, account: string) => Promise<void>
  ```

  End the lease and close its transport. Use the same account key. This does not undo earlier changes or confirm a pending write.

## `context.http`

HTTP(S) and DAV. Use a URL without credentials or fragment (8192 bytes max), up to 32 request headers (16 KiB total), and HTTPS for secrets. Do not set host, framing, proxy, upgrade or method override headers. Response headers use lowercase names and arrays of values (64 KiB total). Inspect status, including 3xx and errors. Only GET and HEAD without OAuth support followSameOrigin: true (up to five redirects; off by default). Up to eight open transfers per invocation. Live requests allow 30 seconds to connect and 30 seconds without network progress by default. Set idleTimeoutMs (integer, 1–3600000) to change the I/O deadline for the request and response, not the connection or source iterator deadline. For OAuth, pass auth: {type: 'oauth', connection: 'account'} instead of an Authorization header. The host checks the target and supplies the token without exposing it to the plugin. OAuth requires HTTPS and identity encoding; omit Cookie, Authorization and Accept-Encoding. No retries. If a write fails, verify the remote state before trying again. Checks never go live: use responses['HTTP METHOD URL'] = {status: 200, body: JSON.stringify({headers: {'ETag': ['v1']}, bodyBase64: 'b2s='})}. Use the exact input URL, exact method case and standard padded Base64 for all bodies (empty: ''). Headers are optional. Provide each redirect target at its resolved URL.

- `context.http.request`

  ```text
  (input: HttpOptions) => Promise<HttpResponse>
  ```

  GET is the default. Method names are case-sensitive HTTP tokens, including DAV and provider extensions. CONNECT, TRACE, TRACK and PRI are unavailable in any case. Treat extensions as writes if the outcome is uncertain. Omit body for GET and HEAD. Send UTF-8 text, a Uint8Array or an async iterable of nonempty Uint8Array chunks. Set Content-Type when needed. Streams and bodies over 1 MiB work with any body-capable method, including REPORT and PROPFIND, without redirects. They have no total size limit. Direct upload (default) sends as the source yields data. Use uploadMode: 'staged' to buffer on temporary disk before sending, for example to validate the entire source or supply Content-Length. Custom iterators must yield within 30 seconds per pull. Pass SDK streams directly to use their transport progress deadlines. A direct upload can stop early on a server response. Cancellation or failure cannot undo bytes already sent. Inspect status and ok (200–299). Consume the response once: iterate body for arbitrary sizes, or await bytes(), text() (UTF-8) or json() for up to 1 MiB. Breaking iteration closes the body. Await close() to discard an unread body or cancel a pending read. Repeated close() calls are safe. Invocation end closes remaining transfers.

## `context.oauth`

Register an OAuth 2.0 client with the provider. Supply its clientId, 1–64 scopes and trusted HTTPS endpoints without queries, fragments or credentials. For a confidential client, set clientAuth to {method: "client_secret_basic", credential: "app-key"} or use client_secret_post. Store the secret separately under that plugin credential name. Never include secrets or pasted tokens in the configuration. Set resourceOrigin to the trusted API origin, e.g. https://api.example. List up to 15 more trusted HTTPS origins in additionalResourceOrigins. Each origin includes the port. Keep the entire client configuration, including scope order, unchanged for a connection (1–110 ASCII letters, digits, dots, underscores or hyphens; not . or ..). Use a separate connection per account. After sign-in, call context.http.request({auth:{type:"oauth", connection:client.connection}, url}) with an absolute HTTPS URL on a trusted origin. Situate uses the refresh token, when available, to renew expired access via tokenUrl before sending the request. If the refresh outcome is uncertain, revoke or remove the connection and sign in again. Check the outcome of an interrupted write before retrying. Tokens stay in this plugin's device-local credentials. To use OAuth for mail, specify up to 16 trusted mailServers before sign-in. Each must match the protocol, host (including case), port and TLS mode exactly. Omit mailServers to deny mail access. The stored client configuration and tokens together must fit in 16 KiB. Token responses must be JSON with access_token, token_type Bearer, positive integer expires_in in seconds, optional refresh_token and, if present, the requested scope set. Checks use only responses keyed by the exact normalized HTTPS URL, each {status: number, body: string}; encode JSON as text. Missing fixtures fail. No live fallback, redirects or automatic request retries.

- `context.oauth.discover`

  ```text
  (issuer: string, format?: "oauth" | "openid") => Promise<OAuthMetadata>
  ```

  Read OAuth authorization server metadata for an exact HTTPS issuer. For https://login.example/realm the default GET path is /.well-known/oauth-authorization-server/realm. Pass 'openid' for /realm/.well-known/openid-configuration. Check the returned endpoints against the provider you trust before copying them into the client. Discovery neither grants access nor changes a connection.

- `context.oauth.clientCredentials`

  ```text
  (client: OAuthClient) => Promise<true>
  ```

  Use clientAuth to obtain a grant for the application on an empty connection. No browser or user sign-in. If the provider issues no refresh token, remove the expired connection before requesting a new grant.

- `context.oauth.introspect`

  ```text
  (client: OAuthClient, token?: "access_token" | "refresh_token") => Promise<OAuthIntrospection>
  ```

  Check the stored access token (default) or refresh token at the configured introspectionUrl without refreshing it. Returns active and, when active and supplied, Unix timestamps in seconds. Checks need JSON text with a boolean active and optional exp, iat and nbf.

- `context.oauth.exchange`

  ```text
  (source: string, client: OAuthClient, audience?: string) => Promise<true>
  ```

  Exchange the source connection's access token for a separate bearer grant (RFC 8693). Use an empty target connection with the same tokenUrl, issuer, clientId and clientAuth. The target resourceOrigin and scopes become resource and scope; pass audience separately, not in tokenParams. Checks need a distinct token and issued_token_type 'urn:ietf:params:oauth:token-type:access_token' in the tokenUrl fixture.

- `context.oauth.authorize`

  ```text
  (client: OAuthClient) => Promise<true>
  ```

  From a user action on desktop, open authorizationUrl in the system browser and wait up to five minutes for sign-in. Register http://127.0.0.1:<dynamic port>/callback and enable authorization code with S256 PKCE. For providers returning iss, set issuer to its exact HTTPS value. Different authorization and token origins require iss. The connection must be empty. Set authorizationParams for browser parameters such as prompt and login_hint. Set tokenParams for provider-specific fields on token requests, including refresh. Use up to 64 non-secret parameters in total. Do not override OAuth fields such as state, scope, redirect_uri or PKCE values. Checks skip the browser and loopback listener and use the tokenUrl fixture, e.g. {status:200,body:'{"access_token":"synthetic-access","token_type":"Bearer","expires_in":3600}' }.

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

Access IMAP mail over verified TLS or mandatory STARTTLS. Use a host name, port, username and device-local credential key, never the secret. Password authentication is the default. Use xoauth2 for a separately managed bearer token. For auth: 'oauth', credential is the connection name from context.oauth. Include the exact IMAP server in mailServers when signing in, including for synthetic sign-in during checks. Use capabilities() before optional commands and enable() for features that require negotiation. Use modified UTF-7 names on rev1 and UTF-8 after negotiating rev2 or UTF8=ACCEPT.

- `context.imap.connect`

  ```text
  (connection: ImapConnection) => Promise<ImapSession>
  ```

  Open one authenticated session. Run one operation at a time and await session.close() in finally. close() drops the socket without expunging; logout() sends LOGOUT first. At most two sessions. Setup steps and stalled I/O expire after 60 seconds. idleTimeoutMs controls how long an unused session stays open (1–1800000 ms, default 60000). idle(ms) waits for input or 1–1740000 ms before sending DONE and collecting updates. Cancelling the invocation interrupts the wait. No automatic retries. If a write loses its completion, check server state before repeating it.

Use session.listMailboxes() for up to 512 mailboxes with attributes. Pass names unchanged (IMAP modified UTF-7). Iterate with for await (const message of session.search({ mailbox: 'INBOX', unseen: true })) to read highest UIDs first. All supplied filters combine by AND. For example, use flagged: true and deleted: false for flagged messages not marked for removal. A positive integer limit stops after that many matches; omit it for all matches. Each search covers the mailbox at opening, excluding later arrivals. An expunge invalidates the search.

Inside the loop, await session.fetchMetadata(message) for flags, byte size and RFC 3339 internal date, or iterate session.fetchRaw(message) for MIME bytes in blocks of up to 512 KiB. Neither marks mail read. Finish or break the raw loop before fetching another message. Finish or break the search before changing mailboxes or starting another search. Keep the mailbox, uidValidity and uid together for this account. Discard partial data on failure. If UIDVALIDITY changes, search again in a new session. These rev1 helpers use printable ASCII inputs (1–1024 bytes), up to 2 MiB and 2048 responses per phase, 1088 KiB per response. Dates in search use IMAP format, e.g. 1-Feb-2026.

Use const box = await session.select("INBOX") to request writes or examine("INBOX") for read-only access. Check box.readOnly. Pass box to uidSearch, sort, thread, expunge or closeMailbox. For UID operations pass {mailbox: box.mailbox, uidValidity: box.uidValidity, uids: [42]} or one ImapMessage. The selection must match. unselect() leaves messages intact. expunge(box) and closeMailbox(box) permanently remove ALL messages flagged \\Deleted in a writable mailbox; closeMailbox also deselects the mailbox. uidExpunge limits removal to the specified UIDs. Inspect response codes such as MODIFIED before assuming a conditional STORE changed every message. COPYUID sets remain compressed strings. append("Drafts", bytes, {flags:["\\\\Draft"]}) accepts a MIME byte stream and returns message when APPENDUID is available. Sources must not use the busy session. Literals are staged in temporary files, then sent with their exact lengths.

list, uidSearch, fetch and command return async iterables. Strings are quoted, {atom:"UNSEEN"} sends a token, arrays group arguments in parentheses, and {literal:bytes} streams bytes. For example, iterate session.uidSearch(box, [{atom:"FROM"}, "reader"], ["ALL"]) or session.fetch(message, [{section:"HEADER"}]). A section defaults to PEEK; markSeen requests a non-PEEK fetch. Events contain line without CRLF or data with literal bytes. continuation marks a line following a literal. Process unsolicited updates and match FETCH UIDs, not sequence numbers. Consume through the tagged completion; breaking early discards the connection. A failed operation may close the session. command("X-EXAMPLE", args) treats the operation as a possible write and clears the cached selection; reselect before typed UID operations. Extensions requiring custom continuation exchanges are not supported. Up to 64 outgoing literals, 256 KiB per line, 512 KiB per response block. For large results use a streaming command rather than a collected result (2048 parts or 2097152 UTF-16 code units).

Checks: set responses["imap.connect"] = {status: 200, body: "<post-authentication replies in call order>"}. Other statuses fail. For listMailboxes append "* LIST () NIL INBOX\r\nL OK done\r\n". For each search or a fetch that selects a different or first mailbox append "* 4 EXISTS\r\n* OK [UIDVALIDITY 7] valid\r\nE OK [READ-ONLY] done\r\n". For each search window (up to 4096 positions) append "* SEARCH 42\r\nS OK done\r\n". For fetchMetadata append "* 1 FETCH (UID 42 FLAGS () RFC822.SIZE 3 INTERNALDATE \"17-Jul-2025 15:10:22 +0200\")\r\nF OK done\r\n". For fetchRaw append "* 1 FETCH (UID 42 RFC822.SIZE 3 BODY[]<0> {3}\r\nabc)\r\nF OK done\r\n". Count literal lengths and subsequent offsets in bytes. No reply is needed for close. New commands use tag X. For select use "* 1 EXISTS\r\n* OK [UIDVALIDITY 7] valid\r\nX OK [READ-WRITE] done\r\n". For append use "+ ready\r\nX OK [APPENDUID 7 42] stored\r\n".

## `context.pop3`

Read and manage a POP3 mailbox over verified TLS (security: 'tls') or mandatory STLS ('starttls'). Supply the host, port, username and device-local credential name. Use password authentication by default, 'xoauth2' for a separately managed bearer token or 'oauth' for a context.oauth connection. Both token modes require SASL XOAUTH2. For OAuth, include the exact POP3 server in mailServers before sign-in, including during checks.

- `context.pop3.connect`

  ```text
  (connection: Pop3Connection) => Promise<Pop3Session>
  ```

  Open up to two sessions. Setup and each command or page time out after 60 seconds. Idle sessions expire after 60 seconds unless opened through context.connections. Await one operation at a time. Always call await session.disconnect() in finally. It closes the socket without committing deletions.

Use capabilities() for CAPA and stat() for message count and total bytes. Iterate list() for sizes or uidl() for server IDs. Pass a positive message number to either to read just that entry. Finish listing before issuing another command. Message numbers apply only to this session. Iterate retr(message) for MIME bytes or top(message, lines) for headers and the first lines of the body. The streams preserve CRLF and remove POP3 dot stuffing. Each wire line can occupy up to 256 KiB. Discard partial data on failure. Breaking a stream with unread server data disconnects the session.

Use noop() to keep the session active. dele(message) marks a message for deletion. rset() clears all marks. Only call quit() when ready to commit and close. Even a negative QUIT reply can mean some messages were removed. Check the mailbox before retrying an uncertain change.

For a transaction extension, pass extension({name: 'X-INFO', args: ['1'], multiline: true}). Match multiline to the server's reply format. Use a command name starting with a letter and containing ASCII letters, digits or hyphens, and separate printable ASCII arguments without spaces. The command can occupy up to 253 bytes. Use the dedicated methods for standard commands. The result contains the text after +OK and any dot-decoded UTF-8 lines. CAPA and extensions allow 2048 lines and 128 KiB of text, up to 4096 bytes per wire line. A rejected command other than QUIT leaves the session open.

Checks: set responses["pop3.connect"] = {status: 200, body: "+OK 1 5\r\n+OK\r\nabc\r\n.\r\n"} for stat() followed by retr(1). Supply post-authentication replies in call order. Append a reply for quit() but none for disconnect(). Missing fixtures and other statuses fail.

## `context.mime`

Create and read EML messages locally, including during checks. ByteSource accepts a Uint8Array or an async iterable of nonempty Uint8Array chunks.

- `context.mime.compose`

  ```text
  (draft: MimeDraft) => ByteStream
  ```

  Return a single-use EML byte stream with Date, Message-ID and encoded headers. Supply from, subject, to (an empty array is valid for drafts) and text or html. Drafts can retain bcc. Remove bcc before composing for SMTP and include blind recipients only in the envelope. Set dateUnixSeconds (UTC, 1970–9999), messageId, inReplyTo and references to preserve a thread. Use bare IDs such as note@example.test, without angle brackets. Supply custom headers as name/value pairs; do not override message, trace or MIME fields. For nested content, replace text, html and attachments with body. A multipart node takes a subtype such as related and a nonempty array or async iterable of parts. Nest up to 12 levels. A bytes part can omit filename and disposition. Use parameters for ASCII media type parameters such as charset or the root type of multipart/related; the composer chooses boundaries. Set disposition to inline and contentId to a bare ID for cid: links. Supply both for multipart/alternative. Each body accepts a string or UTF-8 bytes. Use bare ASCII addresses with optional display names and at most 100 recipients including cc and bcc. Header values must not contain controls. UTF-8 byte limits: subject 512, name 256, filename 200. Supply attachments as an array or async iterable. Each needs a simple filename, a media type without parameters (not multipart or message) and raw bytes. Pass the stream directly to smtp.send as raw. Stopping iteration closes the active source.

- `context.mime.parse`

  ```text
  (raw: ByteSource) => Promise<MimeMessage>
  ```

  Decode up to 1 MiB of EML into mailboxes (including bcc), subject, bare thread IDs, dateUnixSeconds, unfolded headers with lowercase names, text, html and binary attachments with optional contentId. Header values retain encoded words. Use parseStream for larger messages. Missing body formats and subject are null; unnamed files have an empty filename. Treat all output as untrusted: do not render HTML or use filenames as paths. Limits: 64 KiB of top-level headers, 1024 headers, 128 parts, 32 attachments, 12 nesting levels and 100 mailboxes per returned address list. Damaged MIME structure or decoding errors can reject the message.

- `context.mime.parseStream`

  ```text
  (raw: ByteSource) => AsyncIterable<MimeStreamEvent>
  ```

  Read CRLF-delimited EML from a Uint8Array or an async iterable of nonempty byte chunks. Each part starts with headers (depth 0 for the message) and ends with end at the same depth. For multipart messages, the parser emits nested parts and skips preambles and epilogues. For each leaf, it decodes Base64 and quoted-printable and preserves 7bit, 8bit and binary data. Quoted-printable lines may contain up to 998 encoded bytes. Other transfer encodings fail. Header names are lowercase; values are unfolded UTF-8 without encoded-word or parameter decoding. Treat headers, filenames and bodies as untrusted. Limits per header block: 64 KiB, 1024 fields, 998 bytes per line. Supports 12 multipart levels. Only successful completion confirms the full stream parsed; stopping early closes the source.

## `context.smtp`

Submit one message to an authenticated SMTP server using verified implicit TLS (tls) or required STARTTLS (starttls). Use a bare host and explicit port. credential names a device-local plugin credential: a password by default or a bearer token for auth: 'xoauth2'. For auth: 'oauth', set credential to the context.oauth connection name and include this exact SMTP server in mailServers at sign-in. Never pass a secret directly.

- `context.smtp.connect`

  ```text
  (connection: SmtpConnection) => Promise<SmtpSession>
  ```

  Authenticate once and await one operation at a time. Read capabilities as EHLO lines without the greeting. Use verify (VRFY), expand (EXPN), help, noop, reset and close. Use command(verb, argument) for a single-line extension; transport changes, authentication and message transactions use dedicated operations. Negative command replies have a code and no lines. Session send takes raw and envelope with the same staging rules as smtp.send. Use null from for a null reverse path. Set size to announce the staged byte count. DSN requires server support: set envelopeId and returnContent, and use recipient objects for notify and originalRecipient. Extra parameters use a keyword and an optional wire-encoded value. Inspect recipients in input order for RCPT codes. Unless allowPartial is true, any rejected recipient prevents DATA. accepted means the server accepted DATA for recipients with codes 250–252, not that it delivered mail. Never replay a send after interruption or an unknown outcome. Reconnect after errors. Up to four sessions per invocation expire after 60 idle seconds. Checks use the same URL and status as send, with an empty body or JSON containing optional capabilities, recipientCodes and commandLines arrays.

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

Open up to 8 sockets per invocation. You can send, ping, pong or close while one receive is pending. Await each write before starting another. A timeout, cancellation or transport failure drops the socket. A completed send does not confirm delivery, and a failed send may already have reached the peer. The host never redirects, retries or reconnects.

Checks use fixtures keyed by the exact URL. Set status 101 and supply a JSON array as the body (up to 262144 UTF-8 bytes). For example: [{"protocol":"chat"},{"awaitSend":{"text":"hi"}},{"receive":{"pongBase64":"Kg=="}},{"peerClose":{"code":1000,"reason":"done"}}]. Start with protocol only if the client offered protocols. Use send to expect a write in order, or awaitSend to allow a pending read to wait for that write. Each send, awaitSend or receive takes one of text, dataBase64, pingBase64 or pongBase64 (standard padded Base64). End with peerClose to simulate a peer closing or close to check the client's close code and reason. An exhausted script acts like a peer close without a code. A mismatch or unused steps at close fail the check. Other statuses simulate connection failure.

- `context.websocket.connect`

  ```text
  (url: string, options?: WebSocketOptions) => Promise<WebSocketConnection>
  ```

  Use wss:// or ws:// with a literal loopback IP. Omit credentials and fragments; the URL limit is 2048 bytes. Supply custom headers, but leave Host, framing, upgrade, proxy and Sec-WebSocket-* headers to the host. For OAuth, use wss:// and name a connection authorized for the corresponding HTTPS origin; omit Authorization, Cookie and Accept-Encoding. Offer distinct subprotocol tokens in preference order. If offered, the server must select one; socket.protocol is otherwise null. Supply at most 64 headers and 64 protocols (32768 bytes total for names, values and protocols).

  Set maxMessageBytes to 1–1048576 (default 65536, UTF-8 for text). connectTimeoutMs and idleTimeoutMs default to 15000 ms for opening and for transport inactivity. Pass timeoutMs to receive or receiveEvent to replace the idle wait with a deadline for that read. All timeouts take 1–86400000 ms.

  Use send for text or bytes. Use ping and pong for up to 125 bytes. receive returns text, bytes or null on peer close; inspect peerClose for details. It skips up to 16 control frames. receiveEvent also reports ping and pong; the host replies to pings automatically while reading. Breaking a for-await loop closes the socket. close interrupts a pending read and sends one close frame without waiting for a reply. Repeated calls share the result. Optionally supply a code (1000–1003, 1007–1014 or 3000–4999) and a reason of at most 123 UTF-8 bytes.

## `context.network`

Use HTTP or outbound sockets. To keep a socket for later calls, open it through context.connections. Open at most eight sockets at once. Each read or write is limited to 1 MiB. One read and one write may overlap. The default is 30 seconds to connect and 30 seconds without progress in each direction. Set timeoutMs (1–86400000) to limit total network time for a connect, upgrade, read or write instead. Discard the socket after a failed write or upgrade. Never automatically retry an uncertain write.

Checks use exact synthetic responses, never live connections. For sockets, use TCP host:port or TLS host:port with status 200 and a JSON array encoded as text. Each step has one key. Use read or write for base64 bytes. Use waitForWrite with expected base64 bytes to let a read wait for a concurrent write. At the upgrade point, insert a tls step with the expected alpnProtocols, clientIdentity names and selected alpnProtocol. For direct TLS with ALPN or client authentication, put this step first.

- `context.network.request`

  ```text
  (request: PluginHttpRequest) => Promise<{ status: number; body: string; }>
  ```

  Return the status and bounded text body of an HTTP request.

- `context.network.connectTcp`

  ```text
  (address: PluginSocketAddress) => Promise<PluginSocket>
  ```

  Open a plaintext TCP stream. Prefer connectTls for encrypted connections. For STARTTLS, send the protocol command, read and validate the positive reply, then await startTls(options) with no pending I/O. It verifies the original host and returns the negotiated ALPN protocol or null. Never resume plaintext on failure. Read up to a positive integer number of bytes; a short read is not EOF. Only null means EOF. Await writes and close in finally. Repeated closes are safe.

- `context.network.connectTls`

  ```text
  (address: PluginSocketAddress & PluginTlsOptions) => Promise<PluginSocket>
  ```

  Open a TLS stream with certificate and host verification from the start. Both connectTls and startTls accept alpnProtocols in preference order and clientIdentity naming two device credentials: the PEM certificate chain (leaf first) and unencrypted PEM private key. Check socket.alpnProtocol (null if none) before sending application data. Read up to a positive integer number of bytes; only null means EOF. Await writes and close in finally. Repeated closes are safe.

## `context.dependencies`

Call required plugin services.

- `context.dependencies.invoke`

  ```text
  (pluginId: string, exportName: string, args: unknown) => Promise<unknown>
  ```

  Invoke an explicitly declared export of a required plugin. A rejected call may include error.dependencyChain, up to eight entries from caller to origin with pluginId, exportName and optional declared code. The last entry marks skipped calls with intermediateCallsOmitted. The host sets error.outcome for the call, not your earlier actions. Never retry a write with unknown or missing outcome.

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

type PluginWriteResult =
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

type Connection =
  | ImapSession
  | Pop3Session
  | SmtpSession
  | HttpResponse
  | WebSocketConnection
  | PluginSocket;

interface ConnectionOptions {
  account: string;
  idleTimeoutMs?: number;
}

interface ConnectionOpeners {
  pop3: { connect(settings: Pop3Connection): Promise<Pop3Session> };
  smtp: { connect(settings: SmtpConnection): Promise<SmtpSession> };
  imap: { connect(settings: ImapConnection): Promise<ImapSession> };
  http: { request(options: HttpOptions): Promise<HttpResponse> };
  websocket: {
    connect(
      url: string,
      options?: WebSocketOptions,
    ): Promise<WebSocketConnection>;
  };
  network: {
    connectTcp(address: PluginSocketAddress): Promise<PluginSocket>;
    connectTls(
      address: PluginSocketAddress & PluginTlsOptions,
    ): Promise<PluginSocket>;
  };
}

declare const resource: unique symbol;

interface ConnectionLease<T extends Connection> {
  readonly [resource]: T;
}

interface HttpOptions {
  url: string;
  method?: HttpMethod;
  headers?: Record<string, string>;
  followSameOrigin?: boolean;
  idleTimeoutMs?: number;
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

interface OAuthMetadata {
  issuer: string;
  tokenUrl: string;
  authorizationUrl?: string;
  deviceUrl?: string;
  revocationUrl?: string;
  introspectionUrl?: string;
  scopesSupported?: string[];
  grantTypesSupported?: string[];
  tokenEndpointAuthMethodsSupported?: string[];
  codeChallengeMethodsSupported?: string[];
}

interface OAuthClient {
  connection: string;
  clientId: string;
  scopes: readonly string[];
  resourceOrigin: string;
  additionalResourceOrigins?: readonly string[];
  clientAuth?: {
    method: "client_secret_basic" | "client_secret_post";
    credential: string;
  };
  authorizationParams?: Readonly<Record<string, string>>;
  tokenParams?: Readonly<Record<string, string>>;
  introspectionUrl?: string;
  tokenUrl: string;
  authorizationUrl?: string;
  issuer?: string;
  deviceUrl?: string;
  revocationUrl?: string;
  mailServers?: readonly {
    protocol: "imap" | "smtp" | "pop3";
    host: string;
    port: number;
    security: "tls" | "starttls";
  }[];
}

interface OAuthIntrospection {
  active: boolean;
  expiresAt?: number;
  issuedAt?: number;
  notBefore?: number;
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
  idleTimeoutMs?: number;
  credential: string;
  auth?: "password" | "xoauth2" | "oauth";
}

interface ImapSession {
  capabilities(): Promise<string[]>;
  enable(capabilities: string[]): Promise<string[]>;
  noop(): Promise<ImapResult>;
  logout(): Promise<void>;
  list(options?: ImapListOptions): AsyncIterable<ImapResponse>;
  namespace(): Promise<ImapResult>;
  status(mailbox: string, items: ImapStatusItem[]): Promise<ImapResult>;
  subscribe(mailbox: string): Promise<ImapResult>;
  unsubscribe(mailbox: string): Promise<ImapResult>;
  createMailbox(mailbox: string, specialUse?: string[]): Promise<ImapResult>;
  renameMailbox(mailbox: string, to: string): Promise<ImapResult>;
  deleteMailbox(mailbox: string): Promise<ImapResult>;
  select(mailbox: string, options?: ImapSelectOptions): Promise<ImapSelection>;
  examine(mailbox: string, options?: ImapSelectOptions): Promise<ImapSelection>;
  unselect(): Promise<ImapResult>;
  closeMailbox(target: ImapTarget): Promise<ImapResult>;
  expunge(target: ImapTarget): Promise<ImapResult>;
  uidExpunge(messages: ImapMessages): Promise<ImapResult>;
  storeFlags(
    messages: ImapMessages,
    change: ImapChange,
    flags: string[],
    unchangedSince?: string,
  ): Promise<ImapResult>;
  copy(messages: ImapMessages, to: string): Promise<ImapCopyResult>;
  move(messages: ImapMessages, to: string): Promise<ImapCopyResult>;
  append(
    mailbox: string,
    source: ByteSource,
    options?: { flags?: string[]; internalDate?: string; binary?: boolean },
  ): Promise<ImapResult & { message?: ImapMessage }>;
  uidSearch(
    target: ImapTarget,
    criteria: ImapCriteria,
    returns?: ("MIN" | "MAX" | "ALL" | "COUNT" | "SAVE")[],
  ): AsyncIterable<ImapResponse>;
  fetch(
    messages: ImapMessages,
    items: ImapFetchItem[],
    options?: { changedSince?: string; vanished?: boolean },
  ): AsyncIterable<ImapResponse>;
  idle(timeoutMs: number): Promise<ImapResult>;
  sort(
    target: ImapTarget,
    keys: string[],
    criteria: ImapCriteria,
    charset?: string,
  ): AsyncIterable<ImapResponse>;
  thread(
    target: ImapTarget,
    algorithm: "REFERENCES" | "ORDEREDSUBJECT" | "REFS",
    criteria: ImapCriteria,
    charset?: string,
  ): AsyncIterable<ImapResponse>;
  getQuota(root: string): Promise<ImapResult>;
  getQuotaRoot(mailbox: string): Promise<ImapResult>;
  setQuota(root: string, limits: Record<string, number>): Promise<ImapResult>;
  getAcl(mailbox: string): Promise<ImapResult>;
  setAcl(
    mailbox: string,
    identifier: string,
    rights: string,
  ): Promise<ImapResult>;
  deleteAcl(mailbox: string, identifier: string): Promise<ImapResult>;
  listRights(mailbox: string, identifier: string): Promise<ImapResult>;
  myRights(mailbox: string): Promise<ImapResult>;
  getMetadata(
    mailbox: string,
    entries: string[],
    depth?: 0 | 1 | "infinity",
  ): AsyncIterable<ImapResponse>;
  setMetadata(
    mailbox: string,
    entries: Record<string, string | ByteSource | null>,
  ): Promise<ImapResult>;
  gmailSearch(target: ImapTarget, query: string): AsyncIterable<ImapResponse>;
  storeLabels(
    messages: ImapMessages,
    change: ImapChange,
    labels: string[],
  ): Promise<ImapResult>;
  command(
    name: string,
    args?: readonly ImapArgument[],
  ): AsyncIterable<ImapResponse>;
  listMailboxes(): Promise<ImapMailbox[]>;
  search(query: ImapQuery): AsyncIterable<ImapMessage>;
  fetchMetadata(message: ImapMessage): Promise<ImapMetadata>;
  fetchRaw(message: ImapMessage): ByteStream;
  close(): Promise<void>;
}

interface ImapMessage {
  mailbox: string;
  uidValidity: number;
  uid: number;
}

interface Pop3Connection {
  host: string;
  port: number;
  security: "tls" | "starttls";
  username: string;
  credential: string;
  auth?: "password" | "xoauth2" | "oauth";
}

interface Pop3Session {
  capabilities(): Promise<{ name: string; args: string[] }[]>;
  stat(): Promise<{ count: number; size: number }>;
  list(message?: number): AsyncIterable<{ message: number; size: number }>;
  uidl(message?: number): AsyncIterable<{ message: number; uid: string }>;
  top(message: number, lines: number): ByteStream;
  retr(message: number): ByteStream;
  dele(message: number): Promise<void>;
  rset(): Promise<void>;
  noop(): Promise<void>;
  extension(
    command: Pop3Extension,
  ): Promise<{ status: string; lines: string[] }>;
  quit(): Promise<void>;
  disconnect(): Promise<void>;
}

type ByteSource = Uint8Array | ByteStream;

interface MimeDraft {
  readonly messageId?: string;
  readonly inReplyTo?: readonly string[];
  readonly references?: readonly string[];
  readonly dateUnixSeconds?: number;
  readonly headers?: readonly MimeStreamHeader[];
  readonly bcc?: readonly MimeMailbox[];
  readonly body?: MimePart;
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
  readonly messageId: string | null;
  readonly inReplyTo: readonly string[];
  readonly references: readonly string[];
  readonly dateUnixSeconds: number | null;
  readonly headers: readonly MimeStreamHeader[];
  readonly bcc: readonly MimeMailbox[];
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

interface SmtpConnection {
  readonly host: string;
  readonly port: number;
  readonly security: "tls" | "starttls";
  readonly username: string;
  readonly credential: string;
  readonly auth?: "password" | "xoauth2" | "oauth";
}

interface SmtpSession {
  readonly capabilities: readonly string[];
  send(message: {
    readonly envelope: SmtpEnvelope;
    readonly raw: ByteSource;
  }): Promise<SmtpResult>;
  command(verb: string, argument?: string): Promise<SmtpReply>;
  verify(mailbox: string): Promise<SmtpReply>;
  expand(list: string): Promise<SmtpReply>;
  help(topic?: string): Promise<SmtpReply>;
  noop(): Promise<void>;
  reset(): Promise<void>;
  close(): Promise<void>;
}

interface SmtpSubmission extends SmtpConnection {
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

interface WebSocketOptions {
  maxMessageBytes?: number;
  headers?: Record<string, string>;
  auth?: { type: "oauth"; connection: string };
  protocols?: readonly string[];
  connectTimeoutMs?: number;
  idleTimeoutMs?: number;
}

interface WebSocketConnection extends AsyncIterable<
  string | Uint8Array
> {
  readonly protocol: string | null;
  readonly peerClose: { code: number | null; reason: string } | null;
  send(message: string | Uint8Array): Promise<void>;
  ping(data?: Uint8Array): Promise<void>;
  pong(data?: Uint8Array): Promise<void>;
  receive(timeoutMs?: number): Promise<string | Uint8Array | null>;
  receiveEvent(timeoutMs?: number): Promise<WebSocketEvent>;
  close(code?: number, reason?: string): Promise<void>;
}

interface PluginSocketAddress {
  host: string;
  port: number;
  timeoutMs?: number;
}

interface PluginSocket {
  readonly alpnProtocol: string | null;
  startTls(options?: PluginTlsOptions): Promise<string | null>;
  read(maxBytes: number, timeoutMs?: number): Promise<Uint8Array | null>;
  write(bytes: Uint8Array, timeoutMs?: number): Promise<void>;
  close(): Promise<void>;
}

interface PluginTlsOptions {
  timeoutMs?: number;
  alpnProtocols?: readonly string[];
  clientIdentity?: {
    certificateCredential: string;
    privateKeyCredential: string;
  };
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
  | "GET"
  | "HEAD"
  | "OPTIONS"
  | "PROPFIND"
  | "REPORT"
  | "SEARCH"
  | HttpWriteMethod
  | (string & {});

interface ImapResult {
  lines: string[];
  completion: string;
}

interface ImapListOptions {
  reference?: string;
  patterns?: string[];
  select?: ("SUBSCRIBED" | "REMOTE" | "RECURSIVEMATCH" | "SPECIAL-USE")[];
  return?: ("CHILDREN" | "SUBSCRIBED" | "SPECIAL-USE")[];
  status?: ImapStatusItem[];
}

type ImapResponse =
  | { line: string; continuation?: boolean; tagged?: boolean }
  | { data: Uint8Array };

type ImapStatusItem =
  | "MESSAGES"
  | "UNSEEN"
  | "RECENT"
  | "DELETED"
  | "SIZE"
  | "UIDNEXT"
  | "UIDVALIDITY"
  | "HIGHESTMODSEQ"
  | "DELETED-STORAGE";

interface ImapSelectOptions {
  condstore?: boolean;
  qresync?: { uidValidity: number; modSeq: string; knownUids?: string };
}

interface ImapSelection extends ImapTarget, ImapResult {
  readOnly: boolean;
  exists: number;
  highestModSeq?: string;
}

interface ImapTarget {
  mailbox: string;
  uidValidity: number;
}

type ImapMessages = ImapMessage | (ImapTarget & { uids: number[] });

type ImapChange = "add" | "remove" | "replace";

interface ImapCopyResult extends ImapResult {
  copyUid?: { uidValidity: number; source: string; destination: string };
}

type ImapCriteria = readonly ImapArgument[];

type ImapFetchItem =
  | "UID"
  | "BODY"
  | "BODYSTRUCTURE"
  | "FLAGS"
  | "ENVELOPE"
  | "INTERNALDATE"
  | "RFC822.SIZE"
  | "MODSEQ"
  | "X-GM-MSGID"
  | "X-GM-THRID"
  | "X-GM-LABELS"
  | {
      section: string;
      binary?: boolean;
      markSeen?: boolean;
      offset?: number;
      count?: number;
    }
  | { binarySize: string };

type ImapArgument =
  | string
  | { atom: string }
  | { literal: ByteSource; binary?: boolean }
  | readonly ImapArgument[];

interface ImapMailbox {
  name: string;
  attributes: string[];
}

interface ImapQuery {
  mailbox: string;
  unseen?: boolean;
  subject?: string;
  from?: string;
  to?: string;
  cc?: string;
  bcc?: string;
  body?: string;
  text?: string;
  before?: string;
  since?: string;
  larger?: number;
  smaller?: number;
  flagged?: boolean;
  deleted?: boolean;
  answered?: boolean;
  draft?: boolean;
  limit?: number;
}

interface ImapMetadata {
  size: number;
  internalDate: string;
  flags: string[];
}

interface Pop3Extension {
  name: string;
  args?: readonly string[];
  multiline: boolean;
}

interface MimeStreamHeader {
  readonly name: string;
  readonly value: string;
}

interface MimeMailbox {
  readonly address: string;
  readonly name?: string;
}

type MimePart =
  | { readonly text: string | ByteSource }
  | { readonly html: string | ByteSource }
  | MimeContent
  | {
      readonly multipart: string;
      readonly parameters?: Readonly<Record<string, string>>;
      readonly parts: readonly MimePart[] | AsyncIterable<MimePart>;
    };

interface MimeDraftAttachment extends MimeContent {
  readonly filename: string;
}

interface MimeAttachment extends MimeDraftAttachment {
  readonly bytes: Uint8Array;
}

interface SmtpEnvelope {
  readonly from: string | null;
  readonly to: readonly (string | SmtpRecipient)[];
  readonly returnContent?: "FULL" | "HDRS";
  readonly envelopeId?: string;
  readonly size?: boolean;
  readonly smtpUtf8?: boolean;
  readonly parameters?: readonly SmtpParameter[];
  readonly allowPartial?: boolean;
}

interface SmtpResult {
  readonly accepted: boolean;
  readonly recipients: readonly {
    readonly address: string;
    readonly code: number;
  }[];
}

interface SmtpReply {
  readonly code: number;
  readonly lines: readonly string[];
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

type WebSocketEvent =
  | { type: "message"; data: string | Uint8Array }
  | { type: "ping" | "pong"; data: Uint8Array }
  | { type: "close"; code: number | null; reason: string };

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
  | "UNLOCK"
  | "ACL"
  | "BIND"
  | "REBIND"
  | "UNBIND"
  | "MKREDIRECTREF"
  | "UPDATEREDIRECTREF"
  | "ORDERPATCH"
  | "VERSION-CONTROL"
  | "CHECKOUT"
  | "CHECKIN"
  | "UNCHECKOUT"
  | "UPDATE"
  | "LABEL"
  | "MERGE"
  | "MKWORKSPACE"
  | "MKACTIVITY"
  | "BASELINE-CONTROL";

interface MimeContent {
  readonly filename?: string;
  readonly parameters?: Readonly<Record<string, string>>;
  readonly contentId?: string;
  readonly disposition?: "inline" | "attachment";
  readonly contentType: string;
  readonly bytes: ByteSource;
}

interface SmtpRecipient {
  readonly address: string;
  readonly notify?: "NEVER" | readonly ("SUCCESS" | "FAILURE" | "DELAY")[];
  readonly originalRecipient?: string;
  readonly parameters?: readonly SmtpParameter[];
}

interface SmtpParameter {
  readonly name: string;
  readonly value?: string;
}

interface FormatParameter {
  name: string;
  values: string[];
}
```
