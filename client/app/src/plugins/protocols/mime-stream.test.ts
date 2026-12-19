import { expect, it, vi } from "vitest";
import type { MimeStreamEvent } from "./mime-stream";
import { create } from "./outbox";
import type { ByteSource } from "./bytes";

const encode = (value: string) =>
  new Uint8Array(new TextEncoder().encode(value));
const text = (bytes: Uint8Array) => new TextDecoder().decode(bytes);
const draft = {
  from: { address: "sender@example.test" },
  to: [{ address: "reader@example.test" }],
  subject: "Stream",
};
const sample =
  "From: sender@example.test\r\nTo: reader@example.test\r\nSubject: Stream\r\nDate: Tue, 1 Jan 2030 00:00:00 +0000\r\nMessage-ID: <1@example.test>\r\nMIME-Version: 1.0\r\n";
const { parseStream, compose } = create(vi.fn().mockResolvedValue(sample)).mime;

async function* chunks(bytes: Uint8Array, size = 1) {
  for (let i = 0; i < bytes.length; i += size)
    yield bytes.subarray(i, i + size);
}

async function collect(raw: ByteSource) {
  const events: MimeStreamEvent[] = [];
  const bytes: number[] = [];
  for await (const event of parseStream(raw)) {
    if (event.type === "data") bytes.push(...event.bytes);
    else events.push(event);
  }
  return { events, bytes };
}

it("streams repeated binary chunks through a large message without passing bodies to compose", async () => {
  const call = vi.fn().mockResolvedValue(sample);
  const bytes = Uint8Array.from({ length: 65537 }, (_, i) => i % 256);
  let pulls = 0;
  async function* file() {
    for (let i = 0; i < 17; i++) {
      pulls++;
      yield bytes;
    }
  }
  const raw = create(call).mime.compose({
    ...draft,
    text: chunks(encode("héllo\r\n")),
    attachments: [
      {
        filename: "file.bin",
        contentType: "application/octet-stream",
        bytes: file(),
      },
    ],
  });
  async function* fragmented() {
    for await (const block of raw) {
      expect(block.byteLength).toBeLessThanOrEqual(1024 * 1024);
      yield* chunks(block, 4001);
    }
  }
  let part = 0;
  let offset = 0;
  const body: number[] = [];
  for await (const event of parseStream(fragmented())) {
    if (event.type === "headers") {
      if (event.depth === 1) part++;
      if (part === 2)
        expect(event.headers).toContainEqual({
          name: "content-disposition",
          value: 'attachment; filename="file.bin"',
        });
    }
    if (event.type !== "data") continue;
    expect(event.bytes.length).toBeLessThanOrEqual(1024 * 1024);
    if (part === 1) body.push(...event.bytes);
    else {
      if (!offset) expect(pulls).toBe(1);
      for (const byte of event.bytes) {
        if (byte !== bytes[offset % bytes.length])
          throw new Error(`Mismatch at ${offset}`);
        offset++;
      }
    }
  }
  expect(text(new Uint8Array(body))).toBe("héllo\r\n");
  expect(offset).toBe(17 * bytes.length);
  expect(call).toHaveBeenCalledExactlyOnceWith("composeHeaders", {
    ...draft,
    cc: [],
    replyTo: undefined,
  });
});

it("nests plain and HTML alternatives before attachments and keeps UTF-8 characters intact", async () => {
  const plain = "a".repeat(65535) + "📨";
  const message = compose({
    ...draft,
    text: plain,
    html: chunks(encode("<b>hi</b>")),
    attachments: [
      {
        filename: "file.bin",
        contentType: "application/octet-stream",
        bytes: Uint8Array.of(0, 255),
      },
    ],
  });
  const { events, bytes } = await collect(message);
  expect(
    events.flatMap((e) =>
      e.type === "headers"
        ? [
            [
              e.depth,
              e.headers
                .find((h) => h.name === "content-type")
                ?.value.split(";")[0],
            ],
          ]
        : [],
    ),
  ).toEqual([
    [0, "multipart/mixed"],
    [1, "multipart/alternative"],
    [2, "text/plain"],
    [2, "text/html"],
    [1, "application/octet-stream"],
  ]);
  expect(bytes).toEqual([...encode(plain + "<b>hi</b>"), 0, 255]);
});

it("normalizes text and HTML newlines across byte splits without changing attachments", async () => {
  const input = "é\nB\rC\r\nD\r\r\nE\r";
  const canonical = "é\r\nB\r\nC\r\nD\r\n\r\nE\r\n";
  const binary = Uint8Array.of(0, 10, 13, 13, 10, 255);
  for (const bodies of [
    { text: input, html: chunks(encode(input)) },
    { text: chunks(encode(input)), html: input },
    { text: encode(input), html: encode(input) },
  ]) {
    const { bytes } = await collect(
      compose({
        ...draft,
        ...bodies,
        attachments: [
          {
            filename: "raw.bin",
            contentType: "application/octet-stream",
            bytes: chunks(binary),
          },
        ],
      }),
    );
    expect(bytes).toEqual([...encode(canonical + canonical), ...binary]);
  }
});

it("reads an HTML-only message from a single byte array", async () => {
  let raw = "";
  for await (const chunk of compose({ ...draft, html: encode("<p>Hello</p>") }))
    raw += text(chunk);
  expect(raw).toContain("Content-Type: text/html; charset=utf-8\r\n");
  expect(raw).not.toContain("multipart/");
  expect((await collect(encode(raw))).bytes).toEqual([
    ...encode("<p>Hello</p>"),
  ]);
});

it("requires at least one body and accepts an empty string", async () => {
  await expect(collect(compose(draft))).rejects.toThrow(
    "native.plugins.mimeInvalid",
  );
  expect((await collect(compose({ ...draft, text: "" }))).bytes).toEqual([]);
});

const mixed =
  'Content-Type: Multipart/Mixed;\r\n name="a;b"; boundary="a=b"\r\n\r\n';

it.each([1, 5, 4096])(
  "keeps empty siblings and nested parts separate with %i-byte chunks",
  async (size) => {
    const raw =
      mixed +
      "--a=b\r\nContent-Type: text/plain\r\n\r\n" +
      "--a=b\r\nContent-Type: multipart/alternative; boundary=b\r\n\r\n" +
      "--b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\n--b-extra\r\n" +
      "--b\r\nContent-Transfer-Encoding: base64\r\n\r\n--b--\r\n--a=b--";
    const { events, bytes } = await collect(chunks(encode(raw), size));
    expect(bytes).toEqual([...encode("--b-extra")]);
    expect(events.map((e) => `${e.type}:${e.depth}`)).toEqual([
      "headers:0",
      "headers:1",
      "end:1",
      "headers:1",
      "headers:2",
      "end:2",
      "headers:2",
      "end:2",
      "headers:2",
      "end:2",
      "end:1",
      "end:0",
    ]);
  },
);

it("only ignores spaces and tabs after a multipart delimiter", async () => {
  const body = "--a=b--\v\r\n--a=b" + " ".repeat(990) + "x";
  const raw = mixed + "--a=b\r\n\r\n" + body + "\r\n--a=b-- \t";
  expect((await collect(chunks(encode(raw), 64))).bytes).toEqual([
    ...encode(body),
  ]);
});

const quoted = "Content-Transfer-Encoding: quoted-printable\r\n\r\n";

it("decodes fragmented quoted-printable escapes, soft wraps and hard breaks", async () => {
  const raw =
    mixed +
    "--a=b\r\n" +
    quoted +
    "caf=C3=\r\n=a9=20 \t\r\n=00=FF=3D\r\n--a=b--";
  expect((await collect(chunks(encode(raw)))).bytes).toEqual([
    ...encode("café \r\n"),
    0,
    255,
    61,
  ]);
});

it("yields quoted-printable data before reading the rest of a soft-wrapped line", async () => {
  async function* source() {
    yield encode(quoted + "=41=\r\n");
    throw new Error("unexpected read");
  }
  const events = parseStream(source())[Symbol.asyncIterator]();
  expect((await events.next()).value.type).toBe("headers");
  expect((await events.next()).value).toEqual({
    type: "data",
    depth: 0,
    bytes: new Uint8Array([65]),
  });
  await events.return?.();
});

it("preserves raw binary and near delimiters across byte splits, including nested multiparts", async () => {
  const prefix =
    mixed +
    "preamble\r\n--a=b \t\r\nContent-Type: multipart/alternative; boundary=b\r\n\r\n--b\r\nContent-Transfer-Encoding: binary\r\n\r\n";
  const raw = [0, 255, 13, 10, ...encode("--b-extra\r\n--a=b!\r\n")];
  const suffix =
    "\r\n--b--\r\n--a=b\r\nContent-Transfer-Encoding: Base64\r\n\r\nAP\r\n8=\r\n--a=b--\r\nepilogue";
  const { events, bytes } = await collect(
    chunks(new Uint8Array([...encode(prefix), ...raw, ...encode(suffix)])),
  );
  expect(bytes).toEqual([...raw, 0, 255]);
  expect(events.map((e) => [e.type, e.depth])).toEqual([
    ["headers", 0],
    ["headers", 1],
    ["headers", 2],
    ["end", 2],
    ["end", 1],
    ["headers", 1],
    ["end", 1],
    ["end", 0],
  ]);
});

it("emits SMTP-safe Base64 lines, keeps encoded headers and quotes attachment parameters", async () => {
  const message = compose({
    ...draft,
    text: chunks(new Uint8Array(57 * 1024).fill(255), 1000),
    attachments: [
      {
        filename: "Résumé's.txt",
        contentType: "text/plain",
        bytes: chunks(encode("hi")),
      },
    ],
  });
  let raw = "";
  for await (const block of message) raw += text(block);
  expect(raw).toContain("Message-ID: <1@example.test>\r\n");
  expect(raw).not.toContain("7bit");
  expect(raw).toContain(("/".repeat(76) + "\r\n").repeat(1024));
  expect(raw).toContain("filename*=utf-8''R%C3%A9sum%C3%A9%27s.txt");
  expect(raw).toContain("\r\n\r\naGk=\r\n--");
});

it.each([
  "Bad field: a\r\n\r\n",
  " orphan\r\n\r\n",
  "X: 1\nY: 2\r\n\r\n",
  "X: broken",
  "Content-Type: multipart/mixed\r\n\r\n",
  "Content-Type: multipart/mixed; boundary=a; boundary=b\r\n\r\n",
  "Content-Type: text/plain\r\nContent-Type: text/html\r\n\r\n",
  "Content-Transfer-Encoding: unknown\r\n\r\n=FF",
  ...["=", "=4", "=G1", "=4X", "=\n", "bad\rline", "x".repeat(999)].map(
    (data) => quoted + data,
  ),
  mixed + "--a=b\r\n" + quoted + "=F\r\n--a=b--",
  ...["AA", "AB==", "AA==AA==", "AA@="].map(
    (data) => `Content-Transfer-Encoding: base64\r\n\r\n${data}`,
  ),
  mixed + "--a=b--\r\n",
  'Content-Type: multipart/mixed; boundary="abcX\r\n\r\n--abc\r\n\r\nx\r\n--abc--',
  mixed + "--a=b\r\n\r\ntruncated",
  mixed + "--a=b\r\n\r\ntext\r\n--a=b--not-close",
  mixed + "--a=b\r\n" + mixed,
])("rejects malformed or unsupported message %s", async (raw) => {
  await expect(collect(chunks(encode(raw)))).rejects.toThrow(
    "native.plugins.mimeInvalid",
  );
});

it("streams an unbroken raw body larger than one IPC block", async () => {
  const body = new Uint8Array(1024 * 1024 + 1).fill(255);
  async function* source() {
    yield encode(mixed + "--a=b\r\nContent-Transfer-Encoding: binary\r\n\r\n");
    yield body;
    yield encode("\r\n--a=b--");
  }
  let received = 0;
  for await (const event of parseStream(source())) {
    if (event.type !== "data") continue;
    expect(event.bytes.length).toBeLessThanOrEqual(1024 * 1024);
    expect(event.bytes.every((byte) => byte === 255)).toBe(true);
    received += event.bytes.length;
  }
  expect(received).toBe(body.length);
});

it("accepts more than 128 sibling parts from an async attachment source", async () => {
  async function* attachments() {
    for (let i = 0; i < 130; i++)
      yield {
        filename: "empty.txt",
        contentType: "text/plain",
        bytes: chunks(new Uint8Array()),
      };
  }
  const message = compose({
    ...draft,
    text: chunks(encode("text")),
    attachments: attachments(),
  });
  const { events, bytes } = await collect(message);
  expect(
    events.filter((event) => event.depth === 1 && event.type === "end"),
  ).toHaveLength(131);
  expect(bytes).toEqual([...encode("text")]);
});

it("bounds unfinished headers", async () => {
  await expect(collect(chunks(new Uint8Array(65537), 4096))).rejects.toThrow(
    "native.plugins.networkLimit",
  );
});

it.each([
  { filename: "x\r\nBcc: other@example.test", contentType: "text/plain" },
  { filename: "x", contentType: "text/plain\r\nX: bad" },
])("refuses attachment header injection", async (file) => {
  const message = compose({
    ...draft,
    text: chunks(encode("")),
    attachments: [{ ...file, bytes: chunks(encode("")) }],
  });
  await expect(collect(message)).rejects.toThrow("native.plugins.mimeInvalid");
});

it("closes both iterators when the reader stops and never pulls the next block", async () => {
  const closed = vi.fn();
  async function* source() {
    try {
      yield new Uint8Array(65536);
      throw new Error("unexpected read");
    } finally {
      closed();
    }
  }
  for await (const event of parseStream(
    compose({ ...draft, text: source() }),
  )) {
    if (event.type === "data") break;
  }
  expect(closed).toHaveBeenCalledOnce();
});

it("streams a related HTML alternative with a CID and passes only draft headers to native", async () => {
  const call = vi.fn().mockResolvedValue(sample);
  const fields = {
    ...draft,
    to: [],
    bcc: draft.to,
    messageId: "id@example.test",
    inReplyTo: ["prev@example.test"],
    references: ["first@example.test", "prev@example.test"],
    dateUnixSeconds: 1700000000,
    headers: [{ name: "X-Label", value: "draft" }],
  };
  async function* related() {
    yield { html: "<img src=cid:logo@example.test>" };
    yield {
      filename: "logo.png",
      disposition: "inline" as const,
      contentId: "logo@example.test",
      contentType: "image/png",
      bytes: chunks(Uint8Array.of(0, 255)),
    };
  }
  const raw = create(call).mime.compose({
    ...fields,
    body: {
      multipart: "alternative",
      parts: [{ text: "Logo" }, { multipart: "related", parts: related() }],
    },
  });
  const { events, bytes } = await collect(raw);
  expect(call).toHaveBeenCalledWith("composeHeaders", { ...fields, cc: [] });
  expect(events).toContainEqual({
    type: "headers",
    depth: 2,
    headers: [
      { name: "content-type", value: "image/png" },
      { name: "content-disposition", value: 'inline; filename="logo.png"' },
      { name: "content-id", value: "<logo@example.test>" },
      { name: "content-transfer-encoding", value: "base64" },
    ],
  });
  expect(bytes).toEqual([
    ...encode("Logo<img src=cid:logo@example.test>"),
    0,
    255,
  ]);
});

it("rejects multipart and content ID injection and closes nested producers on cancellation", async () => {
  const file = {
    filename: "logo.png",
    contentType: "image/png",
    bytes: Uint8Array.of(1),
  };
  for (const body of [
    { multipart: "mixed\r\nBcc: other", parts: [file] },
    { ...file, contentId: "id>\r\nBcc: other" },
  ]) {
    await expect(collect(compose({ ...draft, body }))).rejects.toThrow(
      "native.plugins.mimeInvalid",
    );
  }
  const closed = vi.fn();
  async function* parts() {
    try {
      yield file;
      throw new Error("read ahead");
    } finally {
      closed();
    }
  }
  for await (const event of parseStream(
    compose({ ...draft, body: { multipart: "mixed", parts: parts() } }),
  )) {
    if (event.type === "headers" && event.depth === 1) break;
  }
  expect(closed).toHaveBeenCalledOnce();
});

it("keeps typed content parameters separate from multipart framing", async () => {
  const part = {
    contentType: "text/calendar",
    bytes: encode("BEGIN:VCALENDAR"),
    parameters: { method: "REQUEST", charset: "utf-8" },
  };
  const { events, bytes } = await collect(
    compose({
      ...draft,
      body: {
        multipart: "related",
        parameters: { type: "text/calendar" },
        parts: [part],
      },
    }),
  );
  expect(events[0]).toMatchObject({
    headers: expect.arrayContaining([
      {
        name: "content-type",
        value: expect.stringContaining(
          'multipart/related; type="text/calendar"; boundary=',
        ),
      },
    ]),
  });
  expect(events[1]).toMatchObject({
    headers: [
      {
        name: "content-type",
        value: 'text/calendar; method="REQUEST"; charset="utf-8"',
      },
      { name: "content-transfer-encoding", value: "base64" },
    ],
  });
  expect(bytes).toEqual([...part.bytes]);
  const invalidParameters: Record<string, string>[] = [
    { boundary: "other" },
    { "X-Label": "\r\nBcc: other" },
  ];
  for (const parameters of invalidParameters) {
    await expect(
      collect(compose({ ...draft, body: { ...part, parameters } })),
    ).rejects.toThrow("native.plugins.mimeInvalid");
  }
});
