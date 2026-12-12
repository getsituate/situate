# Gmail connection for plugins

The Gmail experiment uses a Google Desktop app OAuth client on macOS and Windows. It has no built-in inbox. Plugins that declare a dependency on the installed `situate-gmail` connection can use any connected Gmail account in the current workspace, subject to its permissions. No account selection in the consumer’s settings is required. An account connected in one workspace is not available in another, and its credentials do not sync.

## Test access

Use a separate Google Cloud project with the Gmail API enabled. Set its consent screen to Testing, add the synthetic Google accounts as test users, and create a **Desktop app** OAuth client.

Provide `SITUATE_GOOGLE_TEST_CLIENT_ID` and `SITUATE_GOOGLE_TEST_CLIENT_SECRET` **only when building the desktop app**. The running app does not read them from the environment.

- **Local build:** Put both values in the Git-ignored repository-root `.env` (permissions `0600`), or set them in the environment of the build command. Explicit environment values take precedence, including empty values.
- **GitHub Actions:** In each of the `macos-release` and `windows-release` environments, set `SITUATE_GOOGLE_TEST_CLIENT_ID` as a variable and `SITUATE_GOOGLE_TEST_CLIENT_SECRET` as a secret. Only the release build steps receive them. Both Windows installer architectures and the GitHub macOS release build require both values.

Rename both `SITUATE_GMAIL_TEST_CLIENT_*` settings together if you have an existing setup. Builds still accept the old pair, but don’t combine a new name with an old one. In GitHub Actions, update the variable and secret in both release environments before removing the old pair.

The values are embedded in the native executable. Testers do not need a `.env` or any environment variables. A local build with both values absent or empty cannot connect to either Google service; supplying only one value fails the build. Rebuild the app to change the credentials. A desktop OAuth client secret can be extracted from the executable, so use only the dedicated desktop client for the test project. Never supply server credentials or OAuth tokens. There is no production Google client configuration.

For a new connection, install **Google** under **Settings → Experimental features**. The standalone Gmail connection is no longer available for new installations. Existing installations and their dependent plugins keep working. In a workspace that already contains Gmail, expand **Gmail on this device** on the Gmail card under **Plugins → Connections**. On another device, enable Gmail there and choose **Activate Gmail on this device** before connecting the account again. **Update Gmail settings**, when offered, updates the installed connection without changing accounts or account selections or overwriting local source edits.

Use synthetic mailboxes for tests. Google expires refresh tokens issued by the external OAuth project in Testing after seven days. Situate asks users to reconnect when Google rejects the refresh token, not on a local schedule. Reducing permissions revokes the previous Google grant before the next authorization; revocation can also affect the same Google account connected in other workspaces. Check access in the Google Account if Google does not confirm revocation.

## Google Calendar test access

To test the separate **Google** connection, also enable the Google Calendar API in the same test project. The desktop build uses the same test client for both connections. Enable **Google** under **Settings → Experimental features**, then install it in the workspace and connect an account under **Plugins → Connections**. Choose individual permissions for Gmail or Google Calendar; open the additional permissions for a service to see its full list. The [Google connection guide](../../client/app/src-tauri/plugins/google/README.md) lists the plugin operations and their permissions.

If an installed Google connection needs a newer settings view, choose **Update Google settings** under **Settings → Experimental features**. The update replaces only the settings view and retains the previous version in the plugin’s file history. It does not overwrite unpublished changes or change account permissions.

When you enable Google under **Settings → Experimental features**, Situate offers to switch if Gmail is installed in the workspace. Install Google and connect your account. If any plugins depend on `situate-gmail`, choose **Switch plugins to Google in chat** in Experimental features. The chat is asked to move those plugins to `situate-google` without changing either connection. If you disconnect the account from the old Gmail connection afterward, Google can revoke the new connection too; reconnect it if needed. Use only synthetic calendars and mailboxes in testing.

## iPhone test access

In the separate Google test project, create an **iOS** OAuth client whose bundle identifier matches the app you install. The checkout-specific development build has a different identifier from the distribution app; use the identifier printed by the iOS launcher. Set `SITUATE_GOOGLE_IOS_TEST_CLIENT_ID` in the environment of the Xcode build. The build registers the corresponding callback scheme in the app. Do not supply a client secret or reuse the desktop client. Without the iOS client ID, the Google connection cannot be installed on iOS.

Use a disposable workspace and an approved synthetic Google test account. Install **Google** from **Settings → Experimental features**, then connect the account under **Plugins → Connections**. Check cancellation, successful return from the system sign-in sheet, and a read from the synthetic mailbox and calendar after relaunch. The standalone Gmail package is not supported on iOS.

## Verify the Windows installer

On a native Windows desktop, install the release candidate with a fresh Situate profile and open a disposable workspace. Enable and install **Google**, then connect an allowed test account with mail-reading permission. Confirm that the default browser opens, the sign-in returns to Situate, and the account appears in Google settings. Use the `gmail-inbox` example below with its `situate-gmail` dependency and calls changed to `situate-google` to read subjects from the synthetic mailbox. Reopen Situate and repeat the read to check that the connection survives a restart. Record the installer version, architecture, and Windows version. The automated installer launch check does not exercise Google sign-in.

## Use the connection

These examples use an existing standalone Gmail installation. For a new workspace, use the [Google connection](../../client/app/src-tauri/plugins/google/README.md), which exposes the same mail operations under `situate-google`. In a Plugin Development Chat, ask for the Gmail workflow you want. The chat can inspect the installed connection and read its `README.md` without a second connection or Google sign-in.

Add `"dependencies": ["situate-gmail"]` to the consumer manifest. Use `listAccounts` through `context.dependencies.invoke` in services or chat tools, or through `host.dependencies.invoke` in views. The [package guide](../../client/app/src-tauri/plugins/gmail/README.md) includes synthetic fixtures for consumer checks.

```js
const gmail = (name, args) =>
  context.dependencies.invoke("situate-gmail", name, args);
for (const account of await gmail("listAccounts", {})) {
  if (account.reconnect || !account.permissions.includes("metadata")) continue;
  const page = await gmail("listMetadata", { accountId: account.id });
  // Use page.messages and page.nextPageToken. No message bodies are available here.
}
```

`listAccounts` returns `{ id, email, permissions, missing, partial, reconnect }` for each connected account. Gmail operations take `{ accountId, input? }` and check that account’s permissions and Google grant. Use the account ID from `listAccounts`; there is no implicit default. `selectedAccount` and `selectAccount` remain available for consumers that save a preference. That preference does not restrict access to other connected accounts. `input` is an object; omit it for operations that take no fields. List operations that read mail or drafts accept `pageToken?`, and only `listMessages` and `listThreads` accept `query?`. `listMessages` also accepts `maxResults` (1–50, default 50). Use the same query and page size with the next page token. Successful operations return the corresponding Gmail v1 resource or list; deletes with no response body return `null`.

| Permission     | Exports and input fields                                                                                  | Google scope family        |
| -------------- | --------------------------------------------------------------------------------------------------------- | -------------------------- |
| `labels`       | `listLabels`, `createLabel(name)`, `renameLabel(id, name)`, `deleteLabel(id)`                             | `gmail.labels`             |
| `metadata`     | `listMetadata`, `getMetadata(id)`, `listThreadMetadata`, `getThreadMetadata(id)`; no search or body       | `gmail.metadata`           |
| `read`         | `listMessages`, `getMessage(id, format?)`, `listThreads`, `getThread(id)`, `getAttachment(messageId, id)` | `gmail.readonly`           |
| `send`         | `sendMessage(raw)`                                                                                        | `gmail.send`               |
| `draft`        | `listDrafts`, `getDraft(id)`, `createDraft(raw, threadId?)`, `updateDraft(id, raw)`, `deleteDraft(id)`    | `gmail.compose`            |
| `insert`       | `insertMessage(raw)`                                                                                      | `gmail.insert`             |
| `modify`       | `modifyMessage(id, addLabelIds, removeLabelIds)`, `trashMessage(id)`, `restoreMessage(id)`                | `gmail.modify`             |
| `filtersRead`  | `listFilters`, `getFilter(id)`                                                                            | `gmail.settings.basic`     |
| `filtersWrite` | `createFilter(criteria, action)`, `deleteFilter(id)`                                                      | `gmail.settings.basic`     |
| `delete`       | `deleteMessage(id)`; requires native confirmation                                                         | `https://mail.google.com/` |

`raw` is a base64url-encoded MIME message. For a draft reply, pass the Gmail `threadId` and include the [headers Gmail requires for threading](../../client/app/src-tauri/plugins/google/README.md#gmail-drafts). Filter criteria accept `from`, `to`, `subject`, `query`, and `hasAttachment`; a filter action takes `addLabelIds` and `removeLabelIds`. Send, insert, and message status changes return only message IDs and labels. If Situate reports that Gmail may have completed an action, check Gmail before repeating it. The error identifies whether the failure occurred while refreshing access or calling the Gmail API, and includes the HTTP status and a recognized Google error code when available. Neither the connection nor plugin checks repeat a Gmail write automatically. Plugin checks do not call connected Gmail accounts.

Google may cover several selected operations with one [scope](https://developers.google.com/workspace/gmail/api/auth/scopes). Situate still checks each permission separately. Desktop authorization does not use Google Workspace add-on scopes or `gmail.settings.sharing`.

## Example plugins

Copy the corresponding [example directory](../../client/app/src/plugins/examples/) into a plugin draft:

- `gmail-inbox`: enable **Read message details** and load subjects from all eligible synthetic mailboxes. You can optionally filter to one account in the plugin’s settings.
- `gmail-status-report`: enable **Send email** and ask a chat to send an explicitly addressed report to another synthetic inbox. Specify the sender when more than one connected account can send. Check the sender’s Sent folder and the recipient’s inbox before repeating a timed-out action.

These examples are not installed automatically. Do not use real mailbox data for qualification. No scope is approved for production use in this experiment. Before publicly enabling an OAuth client, review the proposed workflows, plugin reuse, and each transfer of Gmail data against the [Google Workspace user data policy](https://developers.google.com/workspace/workspace-api-user-data-developer-policy), including data sent to AI providers or retained in synchronized chat history. Review the [restricted-scope verification](https://developers.google.com/identity/protocols/oauth2/production-readiness/restricted-scope-verification) requirements separately.
