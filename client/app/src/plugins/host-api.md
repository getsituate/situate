# Using the plugin host

For methods and signatures, see the [view SDK](reference/view.md) and [service SDK](reference/service.md). In plugin development, request `sdk-view` or `sdk-service`.

## AI requests

Use `host.ai` from an action in a plugin view or `context.ai` during a service invocation. Both methods accept a nonblank prompt of at most 16 KiB in UTF-8. Checks and previews reject both calls without opening a chat or contacting a model. Check for the method before offering an action on older app versions.

- `ai.startChat(prompt)` creates a regular chat, submits the prompt as its first message and opens the chat through ordinary navigation. It does not take a placement. It returns `{ conversationId, started, opened, error? }`; `started` confirms submission, not completion or delivery to the model. Inspect the retained chat by ID before retrying a failed handoff. The automatically submitted run cannot start another chat through `start_chat` or `ai.startChat`.
- `ai.prompt(prompt, { model?, connectionId? })` returns completed text without opening a chat, exposing tools or adding workspace context. Omit the options for the user's default chat model. If only `connectionId` is supplied, use that connection's chat model. Unavailable selections and incomplete responses reject. Overrides do not change the user's settings.

## Open a chat draft from a plugin view

Call `host.chat.openDraft(options)` in response to a user action to open a regular chat with an empty message field and removable text attachments. Nothing is sent and no agent run starts. Use this method for a discussion button that lets the user write the first message. It is not available during service invocations and rejects in checks and previews.

For example, pass these options to open a chat to the right of the active pane:

```json
{
  "attachments": [
    { "label": "Garden note", "text": "Reference: garden-note-17" }
  ],
  "placement": { "kind": "new_pane", "edge": "right" }
}
```

Supply 1–16 attachments as `{ label, text }`. Labels must be nonblank, at most 256 UTF-8 bytes, and contain no control characters. Text must be nonblank and contain no null characters, with at most 16 KiB of UTF-8 text across all attachments. Use a label that identifies the source. When the user sends a message, the model receives the saved label and text. Situate does not resolve links or reload the source.

`placement` defaults to `{ kind: "current_pane" }`. The result is `{ conversationId, opened, destination?, placementError? }`. If `opened` is false, the draft is still in the chat list. Inspect or reopen it by `conversationId` rather than creating a duplicate. Check for `host.chat?.openDraft` when supporting older app versions. Do not silently fall back to `ai.startChat`, which would send a message.

## Chat placement

| `kind`          | Destination                                                                                                                                                     |
| --------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `current_pane`  | Open in the focused pane. Back returns to the previous view.                                                                                                    |
| `existing_pane` | Open in the pane selected by `tabId` and `paneId`.                                                                                                              |
| `new_pane`      | Split next to a pane. Choose `edge`: `left`, `right`, `top` or `bottom`. `tabId` defaults to the active tab; `anchorPaneId` defaults to that tab's active pane. |
| `new_tab`       | Open in a newly created tab.                                                                                                                                    |

Use pane and tab IDs, not titles. `destination` returns `{ tabId, paneId }` when opening is confirmed. To open another draft below the first, use `new_pane` with `edge: "bottom"`, the first draft's `destination.tabId` and its `destination.paneId` as `anchorPaneId`.

## Workspace files

Within a service invocation, context.files/config/data.read(path) returns {text,revision}; write(path,text,expectedRevision) uses null only for creation. Stale writes require a fresh read and reconsideration, not blind retries. config/data are plugin-scoped stores. context.credentials.get/set/remove uses device-local credentials; never embed secrets in code, screenshots or fixtures.

Prefer context.files.list(query?), search({...query,text}) and readMany(paths) over process execution for workspace content. query has optional roots (workspace-relative directories, default whole workspace) and extensions (case-insensitive). list/search return sorted [{path,changeToken}] without symlinks or technical paths. Search is a nonempty case-sensitive literal substring of UTF-8 text; binary files are skipped. Missing roots and exceeded limits fail without silent truncation. readMany returns [{path,text,revision}] in input order or fails as a whole: at most 256 files, 1 MiB per file and 16 MiB total. Batches are not atomic workspace snapshots. changeToken is metadata invalidation, not a content revision or identity. config/data do not have list/search/watch.

Queries accept up to 32 roots and 16 extensions. Listing and search inspect at most 10,000 entries at a maximum depth of 64. Search reads at most 16 MiB and accepts a nonempty literal of at most 4,096 UTF-8 bytes. Split larger workloads into smaller queries. No `files.watch` method is available.

## Network and process access

Call a service from the view instead of using browser networking or storage. Await host operations one at a time. Completed calls do not count against a quota. Keep at most 128 requests pending per invocation. After a timeout or interrupted write, check the remote state before trying again.

Choose the [service SDK](reference/service.md) methods that fit your integration. On older app versions, check for a method before offering the action that needs it.

- `context.network.request` returns the status and text body without following redirects. Use `context.http` for response headers, DAV methods, optional same-origin redirects on GET or HEAD, or transfers in chunks. The [DAV example](examples/dav/README.md) shows conditional writes and calendar and address book queries.
- `context.xml`, `context.icalendar` and `context.vcard` parse and serialize data locally. Keep unknown properties when editing a resource. Calendar parsing does not expand recurring events.
- Use `context.imap` to read mail, `context.mime` to parse or compose messages and `context.smtp` to submit them. IMAP and SMTP require verified TLS, either immediately or through STARTTLS. Set `auth: "oauth"` and pass the OAuth connection name as `credential` for a server listed in `mailServers` at sign-in. Otherwise use a device-local credential name for a password or a separately managed bearer token (`auth: "xoauth2"`).
- `context.oauth` handles public-client sign-in. Use `context.http.request` with the connection name to access the trusted HTTPS origin. The provider must support the chosen flow and may require client registration. Start sign-in from a view action in the plugin that owns the connection. For device authorization, display the returned code and verification URL, then finish the attempt in a second service call. Never include tokens in plugin results, logs or chat.
- Use `context.websocket.connect(url)` to exchange messages during one invocation. Close the connection in `finally`. No connection survives the invocation.

Use `http.request` for text, JSON and binary data. Inspect `status` or `ok` even if the request resolves. Read the response once: `text()`, `json()` and `bytes()` materialize up to 1 MiB. For larger transfers, pass `body` directly to a consumer or process one block at a time with `for await`. Close unused responses in `finally`.

For example, to send a protected file as an attachment, authorize the file origin and SMTP server at sign-in. Here `account` is the connection name and `smtp` supplies the mail host, port, security mode and username.

```js
const file = await context.http.request({
  url,
  auth: { type: "oauth", connection: account },
});
try {
  if (!file.ok) return { status: file.status };
  const raw = context.mime.compose({
    from: { address: sender },
    to: [{ address: recipient }],
    subject: "Monthly report",
    text: "The report is attached.",
    attachments: [
      {
        filename: "report.pdf",
        contentType: "application/pdf",
        bytes: file.body,
      },
    ],
  });
  await context.smtp.send({
    ...smtp,
    auth: "oauth",
    credential: account,
    envelope: { from: sender, to: [recipient] },
    raw,
  });
} finally {
  await file.close();
}
```

SMTP stages and validates the message on temporary disk before contacting the server. Success means server acceptance, not delivery. For HTTP uploads, set `body` to a string, a `Uint8Array` or an async iterable of nonempty byte blocks. A direct upload can start before its source finishes. Set `uploadMode: "staged"` to finish reading first or supply a content length. Keep streams in the same invocation; return only small results to views.

For incoming mail, open a session with `await context.imap.connect(settings)`. Iterate over `session.search({ mailbox: "INBOX" })` with `for await`. Pass each result, including mailbox, UID and UIDVALIDITY, to `session.fetchMetadata(message)` or `context.mime.parseStream(session.fetchRaw(message))`. The session fetches pages as needed. Await `session.close()` in `finally`.

### Handling service failures

On errors from the protocol helpers and sockets, inspect `error.outcome` before deciding what to do. It describes the failed operation only. A failed response read does not undo a successful upload.

- `"none"`: no write is in doubt. Handle a failed read or correct the input.
- `"failed"`: the attempted operation failed definitively, for example when an SMTP server rejects a message.
- `"unknown"`: a write, token renewal or revocation may have taken effect. Check the provider before another attempt. Never automatically repeat it.

Use `error.code` to distinguish `invalid`, `limit`, `authorization`, `identityChanged`, `conflict`, `cancelled`, `timeout`, `tls`, `delivery`, `tokenRefresh`, `revocation`, `network` and `failed`. Do not match the display text. A plugin's own iterator can throw its own errors. A later successful operation cannot clear an earlier uncertain write.

### TCP and TLS

Use `context.network.connectTls({host,port})` for verified TLS or `connectTcp({host,port})` for plaintext. TLS starts at connection time; there is no upgrade from plaintext. Each read or write is limited to 1 MiB.

```js
const socket = await context.network.connectTls({ host, port });
try {
  await socket.write(new Uint8Array([1, 2]));
  const chunk = await socket.read(4096);
  // Only null signals EOF. A protocol message may span several reads.
  if (chunk !== null) consume(chunk);
} finally {
  await socket.close();
}
```

Keep sockets within the invocation that opened them. Each invocation can hold up to eight sockets. Await each host operation before starting the next. Reads and writes cannot run concurrently. Connecting times out after 30 seconds. During socket I/O, each successful transfer of bytes resets the 30-second inactivity timer. If a write fails, discard the socket: the peer may have received some bytes. Closing a socket more than once is safe. For synthetic responses, see [checking plugins](../ai/plugin-authoring/checks.md).

Within a [Library original-reading invocation](../ai/document-sources/reference.md#library-profile-version-2), `context.documents.fromFile(path)` reads an absolute regular-file path using desktop permissions. It is available to path-backed workspaces with local process access; reject paths outside the source's agreed folder before invoking it. `context.documents.fromHttp({url,headers?})` performs a GET without redirects and returns `{status,original?}`. Only HTTP 200 yields an original; a different status returns without a handle. Both operations can return `{error}` with `unsupported`, `permission`, `not-found`, `unavailable`, `cancelled` or `too-large`. Originals are limited to 32 MiB and a single successful handle per invocation. HTTP check fixtures encode the body as base64; checks don't access live URLs or the local folder.

context.process.capability() reports availability, platform, interpreter/dialect/args, limits and ownership. Check it before offering native execution. context.process.run({executable,args?,timeoutMs?}) invokes an absolute executable (an .exe on Windows) with literal arguments, default []; scripts require an explicit interpreter. macOS uses POSIX sh; Windows reports Windows PowerShell and its arguments. Commands run in the workspace but are not sandboxed and can access outside files and the network. Use the reported ownership and containment fields; neither platform can stop work delegated to independent services. Initialization has no process capability. No installs, secret injection, permission setup or account setup are automatic.

Process replies contain isError, commandResult:{Ok:{outcome,exitCode,signal,stdout,stderr}}|{Err:ShellError}, beforeHistoryRevision, afterHistoryRevision, reconciliationError and attribution. outcome is exited/cancelled/timedOut; exitCode/signal may be null. Streams contain text,capturedBytes,totalBytes,truncated,incomplete; discarded bytes cannot be recovered. Check isError, exitCode and reconciliationError. Null revisions and uncertainExternalChangesMayCoexist do not attribute every change to the command. Timeout is at most 300000 ms; argv at most 256 entries and 65536 UTF-8 bytes total; Windows also limits the quoted command line to 32767 UTF-16 units including its terminator. No cwd or environment overrides. Synthetic fixtures cannot prove installed programs, external script contents, permissions, accounts or live access.
