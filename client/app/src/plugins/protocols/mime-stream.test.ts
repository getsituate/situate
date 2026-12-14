import { expect, it, vi } from "vitest";
import { createMimeStreams, type MimeStreamEvent } from "./mime-stream";

const encode = (value: string) => new TextEncoder().encode(value);
const text = (bytes: Uint8Array) => new TextDecoder().decode(bytes);
const draft = {
  from: { address: "sender@example.test" },
  to: [{ address: "reader@example.test" }],
  subject: "Stream",
};
const sample = encode(
  "From: sender@example.test\r\nTo: reader@example.test\r\nSubject: Stream\r\nDate: Tue, 1 Jan 2030 00:00:00 +0000\r\nMessage-ID: <1@example.test>\r\nMIME-Version: 1.0\r\nContent-Type: text/plain;\r\n charset=utf-8\r\nContent-Transfer-Encoding: 7bit\r\n\r\nx\r\n",
);
const { parseStream, composeStream } = createMimeStreams(async () => sample);

async function* chunks(bytes: Uint8Array, size = 1) {
  for (let i = 0; i < bytes.length; i += size)
    yield bytes.subarray(i, i + size);
}

async function collect(raw: AsyncIterable<Uint8Array>) {
  const events: MimeStreamEvent[] = [];
  const bytes: number[] = [];
  for await (const event of parseStream(raw)) {
    if (event.type === "data") bytes.push(...event.bytes);
    else events.push(event);
  }
  return { events, bytes };
}

it("streams repeated binary chunks through a large message without passing bodies to compose", async () => {
  const compose = vi.fn(async () => sample);
  const bytes = Uint8Array.from({ length: 65537 }, (_, i) => i % 256);
  let pulls = 0;
  async function* file() {
    for (let i = 0; i < 17; i++) {
      pulls++;
      yield bytes;
    }
  }
  const raw = createMimeStreams(compose).composeStream({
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
  expect(compose).toHaveBeenCalledExactlyOnceWith({
    ...draft,
    cc: [],
    replyTo: undefined,
    text: "x",
  });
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
  const message = composeStream({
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
  const message = composeStream({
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
  const message = composeStream({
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
    composeStream({ ...draft, text: source() }),
  )) {
    if (event.type === "data") break;
  }
  expect(closed).toHaveBeenCalledOnce();
});
