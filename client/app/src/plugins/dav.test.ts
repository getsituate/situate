import { expect, it, vi } from "vitest";
import { create } from "./protocols/http";
import manifest from "./examples/dav/plugin.json";

const origin = "https://dav.example.invalid";
const collection = origin + "/home/";
const dav = "DAV:";
const cal = "urn:ietf:params:xml:ns:caldav";
const card = "urn:ietf:params:xml:ns:carddav";

type Xml = { name: string; namespace?: string; children?: (Xml | string)[] };
function convert(element: Element): Xml {
  return {
    name: element.localName,
    namespace: element.namespaceURI ?? undefined,
    children: [...element.childNodes].map((node) =>
      node instanceof Element ? convert(node) : (node.textContent ?? ""),
    ),
  };
}
function sdk() {
  const call = vi.fn();
  const { http } = create(call);
  return {
    call,
    credentials: {
      get: vi
        .fn()
        .mockResolvedValue(
          JSON.stringify({ origin, authorization: "Bearer synthetic" }),
        ),
    },
    http: { request: vi.fn(http.request) },
    xml: {
      stringify: vi.fn().mockResolvedValue("serialized XML"),
      parse: vi.fn(async (source: string) =>
        convert(
          new DOMParser().parseFromString(source, "application/xml")
            .documentElement,
        ),
      ),
    },
  };
}
type Result = {
  status: number;
  resources?: { url?: string; status?: number }[];
  etag?: string | null;
  body?: string;
};
type Operation = (
  args: Record<string, unknown>,
  context: ReturnType<typeof sdk>,
) => Promise<Result>;
const { default: createService } = import.meta.glob<{
  default: () => Promise<{
    exports: Record<
      "list" | "events" | "contacts" | "read" | "write",
      Operation
    >;
  }>;
}>("./examples/dav/service.js", { eager: true })["./examples/dav/service.js"];
const { exports: api } = await createService();

it("reads known resources without an ETag on a text-only host and never downgrades a write", async () => {
  const request = vi.fn().mockResolvedValue({ status: 200, body: "old host" });
  const legacy = { network: { request } } as unknown as ReturnType<typeof sdk>;
  const args = { collection, href: "file.txt", anonymous: true };
  await expect(api.read(args, legacy)).resolves.toEqual({
    status: 200,
    body: "old host",
    etag: null,
  });
  await expect(
    api.write(
      { ...args, create: true, contentType: "text/plain", body: "draft" },
      legacy,
    ),
  ).rejects.toThrow("native.plugins.unavailable");
  await expect(api.list(args, legacy)).rejects.toThrow(
    "native.plugins.unavailable",
  );
  expect(request).toHaveBeenCalledExactlyOnceWith({
    url: collection + "file.txt",
    method: "GET",
    headers: {},
  });
});
function multi(context: ReturnType<typeof sdk>, responses: string) {
  context.call
    .mockResolvedValueOnce({ status: 207, headers: {}, id: "list" })
    .mockResolvedValueOnce(
      btoa(`<d:multistatus xmlns:d="DAV:">${responses}</d:multistatus>`),
    )
    .mockResolvedValueOnce(null);
}

it("lists resources and keeps property failures separate from resource failures", async () => {
  expect(Object.keys(api).sort()).toEqual([...manifest.exports].sort());
  const context = sdk();
  multi(
    context,
    `
    <d:response><d:href>/home/</d:href>
      <d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>
    </d:response>
    <d:response><d:href>a%20b.txt</d:href>
      <d:propstat><d:prop><getetag xmlns="other">wrong</getetag><d:getetag>"v1"</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>
      <d:propstat><d:prop><d:displayname/></d:prop><d:status>HTTP/1.1 404 Missing</d:status></d:propstat>
    </d:response>
    <d:response><d:href>private</d:href><d:status>HTTP/1.1 403 Forbidden</d:status></d:response>
    <d:response><d:href>invalid</d:href><d:status>not a status</d:status></d:response>
    <d:response><d:href>//elsewhere.invalid/file</d:href><d:status>HTTP/1.1 200 OK</d:status></d:response>`,
  );
  expect(await api.list({ collection, anonymous: true }, context)).toEqual({
    status: 207,
    resources: [
      { url: collection, status: 200, collection: true, propertyErrors: [] },
      {
        url: collection + "a%20b.txt",
        status: 200,
        etag: '"v1"',
        propertyErrors: [{ status: 404, properties: ["displayname"] }],
      },
      { url: collection + "private", status: 403 },
      { error: "invalid-response" },
      { error: "invalid-href" },
    ],
  });
  expect(context.credentials.get).not.toHaveBeenCalled();
  expect(context.http.request).toHaveBeenCalledWith({
    url: collection,
    method: "PROPFIND",
    headers: { Depth: "1", "Content-Type": "application/xml; charset=utf-8" },
    body: "serialized XML",
  });
  expect(context.xml.stringify).toHaveBeenCalledWith(
    expect.objectContaining({ namespace: dav, name: "propfind" }),
  );
});

it("queries events, reads the original and submits one conditional update with the fresh ETag", async () => {
  const context = sdk();
  const url = collection + "meeting.ics";
  const body =
    "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:meeting\r\nDTSTAMP:20261214T120000Z\r\nDTSTART:20261215T120000Z\r\nSUMMARY:Lunch\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
  multi(
    context,
    `<d:response><d:href>${url}</d:href><d:propstat><d:prop><d:getetag>"old"</d:getetag></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>`,
  );
  context.call
    .mockResolvedValueOnce({
      status: 200,
      headers: { etag: ['"fresh"'] },
      id: "file",
    })
    .mockResolvedValueOnce(btoa(body))
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce({ status: 412, headers: {}, id: "conflict" })
    .mockResolvedValueOnce(null);
  const report = await api.events({ collection }, context);
  expect(context.xml.stringify.mock.calls[0][0]).toMatchObject({
    name: "calendar-query",
    namespace: cal,
    children: [
      {
        name: "prop",
        namespace: dav,
        children: [{ name: "getetag", namespace: dav }],
      },
      {
        name: "filter",
        namespace: cal,
        children: [
          {
            name: "comp-filter",
            namespace: cal,
            attributes: [{ name: "name", value: "VCALENDAR" }],
            children: [
              {
                name: "comp-filter",
                namespace: cal,
                attributes: [{ name: "name", value: "VEVENT" }],
              },
            ],
          },
        ],
      },
    ],
  });
  const href = report.resources?.[0].url;
  const original = await api.read({ collection, href }, context);
  expect(original).toEqual({ status: 200, etag: '"fresh"', body });
  const updated = original.body!.replace("Lunch", "Team lunch");
  expect(
    await api.write(
      {
        collection,
        href,
        body: updated,
        contentType: "text/calendar",
        etag: original.etag,
      },
      context,
    ),
  ).toEqual({ status: 412 });
  expect(context.call).toHaveBeenLastCalledWith("abort", { id: "conflict" });
  expect(context.http.request.mock.calls).toEqual([
    [
      {
        url: collection,
        method: "REPORT",
        headers: {
          Depth: "1",
          "Content-Type": "application/xml; charset=utf-8",
          Authorization: "Bearer synthetic",
        },
        body: "serialized XML",
      },
    ],
    [{ url, method: "GET", headers: { Authorization: "Bearer synthetic" } }],
    [
      {
        url,
        method: "PUT",
        headers: {
          Authorization: "Bearer synthetic",
          "If-Match": '"fresh"',
          "Content-Type": "text/calendar; charset=utf-8",
        },
        body: updated,
      },
    ],
  ]);
});

it("passes contact search text as XML data and preserves HTTP failures", async () => {
  const context = sdk();
  context.call
    .mockResolvedValueOnce({ status: 401, headers: {}, id: "denied" })
    .mockResolvedValueOnce(null);
  const name = "A & B <team>";
  expect(await api.contacts({ collection, name }, context)).toEqual({
    status: 401,
  });
  expect(context.xml.stringify.mock.calls[0][0]).toMatchObject({
    name: "addressbook-query",
    namespace: card,
    children: [
      { name: "prop", namespace: dav },
      {
        name: "filter",
        namespace: card,
        children: [
          {
            name: "prop-filter",
            namespace: card,
            attributes: [{ name: "name", value: "FN" }],
            children: [
              { name: "text-match", namespace: card, children: [name] },
            ],
          },
        ],
      },
    ],
  });
  expect(context.http.request).toHaveBeenCalledWith(
    expect.objectContaining({ method: "REPORT" }),
  );
  expect(context.xml.parse).not.toHaveBeenCalled();
  expect(context.call).toHaveBeenLastCalledWith("abort", { id: "denied" });
});

it("rejects malformed credentials without exposing their contents", async () => {
  const context = sdk();
  context.credentials.get.mockResolvedValue("not-json-private");
  await expect(
    api.read({ collection, href: "notes.txt" }, context),
  ).rejects.toThrow(/^Invalid DAV credential format$/);
  expect(context.http.request).not.toHaveBeenCalled();
});

const file = {
  collection,
  href: "notes.txt",
  body: "draft",
  contentType: "text/plain",
};
it("creates only if absent and never repeats an uncertain write", async () => {
  const context = sdk();
  context.call
    .mockResolvedValueOnce({
      status: 201,
      headers: { etag: ['"v1"'] },
      id: "created",
    })
    .mockResolvedValueOnce(null)
    .mockRejectedValueOnce(new Error("interrupted"));
  expect(await api.write({ ...file, create: true }, context)).toEqual({
    status: 201,
    etag: '"v1"',
  });
  expect(context.call).toHaveBeenLastCalledWith("abort", { id: "created" });
  expect(context.http.request.mock.calls[0][0].headers?.["If-None-Match"]).toBe(
    "*",
  );
  await expect(api.write({ ...file, etag: '"v1"' }, context)).rejects.toThrow(
    "interrupted",
  );
  expect(context.http.request).toHaveBeenCalledTimes(2);
});

it.each([
  {},
  { etag: "*" },
  { etag: 'W/"weak"' },
  { etag: '"one", "two"' },
  { etag: '"old"', create: true },
])("rejects unsafe write conditions %j", async (condition) => {
  const context = sdk();
  await expect(api.write({ ...file, ...condition }, context)).rejects.toThrow();
  expect(context.http.request).not.toHaveBeenCalled();
});

it.each([
  { collection: "https://other.invalid/" },
  { collection: "http://dav.example.invalid/" },
  { href: "//other.invalid/file" },
  { href: "https://user@dav.example.invalid/home/file" },
  { href: "../outside" },
  { href: "https://dav.example.invalid:9999/home/file" },
])("does not send credentials to an untrusted target %j", async (target) => {
  const context = sdk();
  await expect(api.read({ ...file, ...target }, context)).rejects.toThrow();
  expect(context.http.request).not.toHaveBeenCalled();
});
