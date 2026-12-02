# Google connection

Enable **Google** in **Settings → Experimental features**, install it in the workspace, then connect a test account in **Plugins → Connections → Google**. Choose only the Gmail and Google Calendar actions you want plugins in that workspace to perform. The Google Cloud test project must have the APIs enabled; access is limited to test users and expires after seven days. Tokens stay on the device.

Google is separate from the Gmail connection. To switch, connect the account in Google and change your consumer's dependency from `situate-gmail` to `situate-google`. The old connection and its selections are not migrated. Disconnecting an account or reducing its permissions revokes that account’s Google grant and may require reconnecting it in other installations.

## Use the connection from a plugin

Declare `"dependencies": ["situate-google"]` and call `listAccounts` through `context.dependencies.invoke` in a service or `host.dependencies.invoke` in a view. Each account returns `id`, `email`, `permissions`, `missing`, `partial`, and `reconnect`. Gmail exports use the same arguments as the Gmail connection. Manage consent in the Google connection settings, not the calling plugin.

### Gmail drafts

`createDraft` takes `input: { raw, threadId? }` and requires draft permission. To draft a reply, pass the Gmail thread ID as `threadId`. Gmail also requires the base64url-encoded MIME message in `raw` to have a matching `Subject` and valid `In-Reply-To` and `References` headers. Use the original message’s `Message-ID` header for `In-Reply-To`, not Gmail’s internal message ID. Omit `threadId` for a standalone draft. This operation does not send the message.

### Calendar operations

Use `calendarRequest` with `{ accountId, input: { operation, path?, query?, body? } }`. Calendar results use Google Calendar v3 resources. Deleting a calendar or clearing the primary calendar requires confirmation. If the outcome of a write is uncertain, check Google Calendar before repeating it.

```js
const google = (name, args = {}) =>
  context.dependencies.invoke("situate-google", name, args);

for (const account of await google("listAccounts")) {
  if (account.reconnect || !account.permissions.includes("calendarReadEvents"))
    continue;
  const events = await google("calendarRequest", {
    accountId: account.id,
    input: {
      operation: "listEvents",
      path: { calendarId: "primary" },
      query: { maxResults: 25, singleEvents: true },
    },
  });
  // Use events.items and events.nextPageToken.
}
```

| Area                | Operations                                                                                                                             | Path fields                                                 |
| ------------------- | -------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------- |
| Availability        | `queryAvailability`                                                                                                                    | —                                                           |
| Events              | `listEvents`, `getEvent`, `listEventInstances`, `createEvent`, `importEvent`, `quickAddEvent`, `editEvent`, `moveEvent`, `deleteEvent` | `calendarId`; also `eventId` for individual existing events |
| Calendar list       | `listCalendars`, `getCalendarListEntry`, `addCalendarToList`, `editCalendarListEntry`, `removeCalendarFromList`                        | `calendarId` when reading, editing, or removing one entry   |
| Calendar properties | `getCalendar`, `createCalendar`, `editCalendar`, `deleteCalendar`, `clearPrimaryCalendar`                                              | `calendarId` for get, edit, and delete                      |
| Settings            | `listSettings`, `getSetting`                                                                                                           | `setting` for get                                           |
| Sharing             | `listSharing`, `getSharing`, `addSharing`, `editSharing`, `removeSharing`                                                              | `calendarId`; also `ruleId` for an existing rule            |

Availability queries and operations that create, import, or edit resources use a Google Calendar v3 JSON `body`. Quick-add and move instead take `query.text` and `query.destination`, respectively. Set `query.sendUpdates` for supported event writes if the user wants guest notifications. For list operations, use `query.pageToken` with the next page token when Google returns one.

A calendar operation requires both the account’s selected action and the corresponding grant from Google. A wider grant for one action does not broaden a different action: for example, if the Google token can read every calendar but the selected read permission only covers owned calendars, the connection refuses the read rather than exposing other calendars. Choose the same calendar range for those actions, or use another account. Workspace add-on scopes and blanket calendar scopes are not requested.

### Plugin checks

Checks never contact Google or use connected accounts. Define fixture responses at `POST https://google.situate.invalid/listAccounts`, `POST https://google.situate.invalid/calendar/<operation>`, or `POST https://google.situate.invalid/<gmailExport>` for the operations your check calls.
