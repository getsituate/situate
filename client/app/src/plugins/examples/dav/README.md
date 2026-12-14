# DAV connection sample

Listing, queries and conditional writes require a Situate build with `context.http.request` and `context.xml`. On older hosts, `read` can still fetch a known text resource through `context.network.request`, but returns `etag: null`. If your consumer requires more than this read operation, declare the first supporting release as `minimumAppVersion` in its manifest. In plugin development, stage `plugin.json`, `service.js` and `xml.js` together at the code root of a new `sample-dav` connection. Check and activate the package. Declare `"dependencies": ["sample-dav"]` in each consumer.

Use the final HTTPS collection URL ending in `/`, without credentials, query or fragment. For a public collection, pass `anonymous: true` on each call. The connection does not follow redirects or discover account URLs.

For authenticated access, integrate your account sign-in flow in **this connection's service**. The sample has no sign-in screen. After sign-in, save the trusted server origin and complete Authorization header together on each device:

```js
await context.credentials.set(
  "dav",
  JSON.stringify({ origin: new URL(trustedServer).origin, authorization }),
);
```

Keep the header out of service arguments, plugin files and logs. Only one origin is authorized at a time. Omit `anonymous` to require its credential. Remove it with `await context.credentials.remove("dav")` on sign-out.

## Read a contact from a consumer service

```js
const collection = "https://dav.example.invalid/books/team/";
const call = (operation, args) =>
  context.dependencies.invoke("sample-dav", operation, { collection, ...args });
const report = await call("contacts", { name: "Morgan" });
if (report.status !== 207) throw new Error(`REPORT: ${report.status}`);
for (const item of report.resources) {
  if (item.status !== 200) continue;
  const card = await call("read", { href: item.url });
  if (card.status === 200) return context.vcard.parse(card.body);
}
```

`contacts` matches formatted names (`FN`). Use `events` without a name for calendar events and `context.icalendar.parse` on the returned GET body. `list` requests the collection itself and its immediate members. Inspect each entry's `status`, `propertyErrors` or `error` before using its metadata. An invalid or out-of-collection href gives no usable URL.

`read` returns UTF-8 text and an ETag when available. To save an explicit edit, call `write` with `href`, the full `body`, a `contentType` such as `text/vcard`, and the strong `etag` from that read, including quotes. For a new file, pass `create: true` instead of `etag`. Only 200, 201 and 204 confirm a save. On 412, read the current file and reconcile the change. If the call was interrupted, check the server before deciding whether to submit another write.
