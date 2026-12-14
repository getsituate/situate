import type { MimeDraft, MimeMailbox } from "./outbox";

export interface MimeStreamAttachment {
  readonly filename: string;
  readonly contentType: string;
  readonly bytes: AsyncIterable<Uint8Array>;
}

export interface MimeStreamDraft {
  readonly from: MimeMailbox;
  readonly to: readonly MimeMailbox[];
  readonly cc?: readonly MimeMailbox[];
  readonly replyTo?: MimeMailbox;
  readonly subject: string;
  readonly text: AsyncIterable<Uint8Array>;
  readonly attachments?:
    readonly MimeStreamAttachment[] | AsyncIterable<MimeStreamAttachment>;
}

export interface MimeStreamHeader {
  readonly name: string;
  readonly value: string;
}

export type MimeStreamEvent =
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

export interface MimeStreams {
  composeStream(draft: MimeStreamDraft): AsyncIterable<Uint8Array>;
  parseStream(raw: AsyncIterable<Uint8Array>): AsyncIterable<MimeStreamEvent>;
}

const encoder = new TextEncoder();
const headerLimit = 64 * 1024;
const boundary = "=_situate_mixed";
const token = /^[!#$%&'*+.^_`|~0-9A-Za-z-]+/;

function invalid(): never {
  throw new Error("native.plugins.mimeInvalid");
}

function limit(): never {
  throw new RangeError("native.plugins.networkLimit");
}

function binary(bytes: Uint8Array): string {
  let value = "";
  for (let i = 0; i < bytes.length; i += 8192)
    value += String.fromCharCode(...bytes.subarray(i, i + 8192));
  return value;
}

function octets(value: string): Uint8Array {
  const bytes = new Uint8Array(value.length);
  for (let i = 0; i < value.length; i++) bytes[i] = value.charCodeAt(i);
  return bytes;
}

function checkChunk(bytes: Uint8Array) {
  if (
    !ArrayBuffer.isView(bytes) ||
    Object.prototype.toString.call(bytes) !== "[object Uint8Array]"
  )
    throw new TypeError("ipc_invalid_arguments");
}

async function* base64(source: AsyncIterable<Uint8Array>) {
  // 57 bytes encode to one 76-character line without padding.
  const block = new Uint8Array(57 * 1024);
  let used = 0;
  for await (const bytes of source) {
    checkChunk(bytes);
    for (let i = 0; i < bytes.length;) {
      const count = Math.min(bytes.length - i, block.length - used);
      block.set(bytes.subarray(i, i + count), used);
      i += count;
      used += count;
      if (used === block.length) {
        yield octets(btoa(binary(block)).replace(/.{76}/g, "$&\r\n"));
        used = 0;
      }
    }
  }
  if (used)
    yield octets(
      btoa(binary(block.subarray(0, used))).replace(/.{76}(?=.)/g, "$&\r\n"),
    );
}

function attachmentHeaders({ filename, contentType }: MimeStreamAttachment) {
  if (
    typeof filename !== "string" ||
    !filename ||
    filename.length > 200 ||
    encoder.encode(filename).length > 200 ||
    /[\p{Cc}\p{Cs}"/\\]/u.test(filename) ||
    typeof contentType !== "string" ||
    contentType.length > 127 ||
    contentType.includes("*") ||
    contentType.split("/").length !== 2 ||
    contentType.split("/").some((part) => part.match(token)?.[0] !== part) ||
    /^(multipart|message)\//i.test(contentType)
  )
    invalid();
  const parameter = /^[ -~]+$/.test(filename)
    ? `filename="${filename}"`
    : `filename*=utf-8''${encodeURIComponent(filename).replace(/['()*]/g, (c) => `%${c.charCodeAt(0).toString(16)}`)}`;
  return `Content-Type: ${contentType}\r\nContent-Disposition: attachment; ${parameter}`;
}

function mailbox({ address, name }: MimeMailbox) {
  if (
    typeof address !== "string" ||
    address.length > 254 ||
    (name !== undefined && (typeof name !== "string" || name.length > 256))
  )
    invalid();
  return { address, name };
}

type Compose = (draft: MimeDraft) => Promise<Uint8Array>;

async function messageHeaders(
  compose: Compose,
  { from, to, cc = [], replyTo, subject }: MimeStreamDraft,
) {
  if (
    !Array.isArray(to) ||
    !Array.isArray(cc) ||
    to.length + cc.length > 100 ||
    typeof subject !== "string" ||
    subject.length > 512
  )
    invalid();
  const sample = await compose({
    from: mailbox(from),
    to: to.map(mailbox),
    cc: cc.map(mailbox),
    replyTo: replyTo && mailbox(replyTo),
    subject,
    text: "x",
  });
  const raw = binary(sample);
  const end = raw.indexOf("\r\n\r\n");
  if (end < 1) invalid();
  const fields = raw
    .slice(0, end)
    .split(/\r\n(?![ \t])/)
    .filter((field) => !/^(?:content-[^:]+|mime-version):/i.test(field));
  fields.push(
    "MIME-Version: 1.0",
    `Content-Type: multipart/mixed; boundary="${boundary}"`,
  );
  const headers = fields.join("\r\n") + "\r\n\r\n";
  if (headers.length > headerLimit) limit();
  return octets(headers);
}

export function createMimeStreams(compose: Compose): MimeStreams {
  return {
    async *composeStream(draft) {
      yield await messageHeaders(compose, draft);
      // A delimiter cannot occur in a Base64 body: '-' is outside its alphabet.
      const transfer = "\r\nContent-Transfer-Encoding: base64\r\n\r\n";
      yield octets(
        `--${boundary}\r\nContent-Type: text/plain; charset=utf-8${transfer}`,
      );
      yield* base64(draft.text);
      for await (const file of draft.attachments ?? []) {
        yield octets(
          `\r\n--${boundary}\r\n${attachmentHeaders(file)}${transfer}`,
        );
        yield* base64(file.bytes);
      }
      yield octets(`\r\n--${boundary}--\r\n`);
    },
    parseStream,
  };
}

function parseHeaders(block: string): MimeStreamHeader[] {
  const headers: MimeStreamHeader[] = [];
  if (!block) return headers;
  for (const line of block.split("\r\n")) {
    if (line.length > 998 || /[^\t -~\x80-\xff]/.test(line)) invalid();
  }
  for (const line of block.replace(/\r\n(?=[ \t])/g, "").split("\r\n")) {
    const colon = line.indexOf(":");
    if (colon < 1 || !/^[!-9;-~]+$/.test(line.slice(0, colon))) invalid();
    let value: string;
    try {
      value = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(
        octets(line.slice(colon + 1)),
      );
    } catch {
      invalid();
    }
    let end = value.length;
    while (end && (value[end - 1] === " " || value[end - 1] === "\t")) end--;
    headers.push({
      name: line.slice(0, colon).toLowerCase(),
      value: value.slice(0, end).replace(/^[ \t]+/, ""),
    });
    if (headers.length > 1024) limit();
  }
  return headers;
}

function single(headers: MimeStreamHeader[], name: string) {
  const fields = headers.filter((field) => field.name === name);
  if (fields.length > 1) invalid();
  return fields[0]?.value;
}

function multipartBoundary(contentType: string) {
  const media = contentType.split(";", 1)[0].trimEnd();
  const parts = media.split("/");
  if (
    parts.length !== 2 ||
    parts.some((part) => part.match(token)?.[0] !== part)
  )
    invalid();
  if (parts[0].toLowerCase() !== "multipart") return;
  let rest = contentType.slice(media.length).trimStart();
  let delimiter: string | undefined;
  while (rest) {
    const parameter =
      /^;[ \t]*([^=; \t]+)[ \t]*=[ \t]*("(?:[^"\\]|\\.)*"|[^; \t"]+)/.exec(
        rest,
      );
    if (!parameter) invalid();
    const [, name, value] = parameter;
    if (
      name.match(token)?.[0] !== name ||
      (!value.startsWith('"') && value.match(token)?.[0] !== value)
    )
      invalid();
    if (name.toLowerCase() === "boundary") {
      if (delimiter !== undefined) invalid();
      delimiter = value.startsWith('"')
        ? value.slice(1, -1).replace(/\\(.)/g, "$1")
        : value;
    }
    rest = rest.slice(parameter[0].length).trimStart();
  }
  if (
    !delimiter ||
    !/^[A-Za-z0-9'()+_,./:=? -]{1,70}$/.test(delimiter) ||
    delimiter.endsWith(" ")
  )
    invalid();
  return delimiter;
}

class Body {
  private carry = "";
  private padded = false;
  constructor(private readonly encoding: string) {}

  private quotedPrintable(chunk: string, final: boolean) {
    const lines = (this.carry + chunk).split("\r\n");
    this.carry = final ? "" : (lines.pop() ?? "");
    if (this.carry.length > (this.carry.endsWith("\r") ? 999 : 998)) invalid();
    let decoded = "";
    for (const [index, line] of lines.entries()) {
      if (line.length > 998 || /[^\t -~]/.test(line)) invalid();
      const terminated = !final || index < lines.length - 1;
      const value = line.trimEnd();
      const soft = terminated && value.endsWith("=");
      const content = soft ? value.slice(0, -1) : value;
      if (/=(?![\da-f]{2})/i.test(content)) invalid();
      decoded += content.replace(/=([\da-f]{2})/gi, (_, hex) =>
        String.fromCharCode(Number.parseInt(hex, 16)),
      );
      if (terminated && !soft) decoded += "\r\n";
    }
    return octets(decoded);
  }

  decode(chunk: string, final: boolean) {
    if (this.encoding === "quoted-printable")
      return this.quotedPrintable(chunk, final);
    if (this.encoding !== "base64") return octets(chunk);
    const data = this.carry + chunk.replace(/[ \t\r\n]/g, "");
    if (this.padded && data) invalid();
    const end = data.length - (data.length % 4);
    this.carry = data.slice(end);
    const complete = data.slice(0, end);
    let decoded: string;
    try {
      decoded = atob(complete);
    } catch {
      invalid();
    }
    if (btoa(decoded) !== complete) invalid();
    this.padded = complete.endsWith("=") || this.padded;
    return octets(decoded);
  }

  finish() {
    if (this.carry) invalid();
  }
}

async function* blocks(raw: AsyncIterable<Uint8Array>) {
  for await (const bytes of raw) {
    checkChunk(bytes);
    for (let i = 0; i < bytes.length; i += 32768)
      yield binary(bytes.subarray(i, i + 32768));
  }
  yield null;
}

interface Multipart {
  delimiter: string;
  started: boolean;
}

function scanBody(
  buffer: string,
  stack: Multipart[],
  eof: boolean,
  firstLine: boolean,
) {
  const parent = stack.at(-1);
  if (!parent) return { count: buffer.length };
  let start = 0;
  while (true) {
    // A delimiter immediately after headers shares their last CRLF, even for an empty leaf.
    const immediate = firstLine && start === 0 && buffer.startsWith("--");
    const marker = immediate ? 0 : buffer.indexOf("\r\n--", start);
    if (marker < 0)
      return { count: eof ? buffer.length : Math.max(0, buffer.length - 3) };
    start = immediate ? 2 : marker + 4;
    const end = buffer.indexOf("\r\n", start);
    const lineLength = (end < 0 ? buffer.length : end) - (start - 2);
    if (end < 0 && !eof && lineLength <= 999) return { count: marker };
    if (lineLength > 998) continue;
    const line = buffer
      .slice(start, end < 0 ? undefined : end)
      .replace(/[ \t]+$/, "");
    const close = line === parent.delimiter + "--";
    if (close || line === parent.delimiter) {
      if (close ? !parent.started : end < 0) invalid();
      return { count: marker, close, next: end < 0 ? buffer.length : end };
    }
    if (
      stack.some(
        ({ delimiter }) => line === delimiter || line === delimiter + "--",
      )
    )
      invalid();
  }
}

function startPart(headers: MimeStreamHeader[], stack: Multipart[]) {
  const delimiter = multipartBoundary(
    single(headers, "content-type") ?? "text/plain",
  );
  const encoding = (
    single(headers, "content-transfer-encoding") ?? "7bit"
  ).toLowerCase();
  if (
    !["binary", "7bit", "8bit"].includes(encoding) &&
    (delimiter || !["base64", "quoted-printable"].includes(encoding))
  )
    invalid();
  if (!delimiter) return new Body(encoding);
  if (stack.length >= 12) limit();
  if (
    stack.some(
      (parent) =>
        delimiter === parent.delimiter ||
        delimiter === parent.delimiter + "--" ||
        delimiter + "--" === parent.delimiter,
    )
  )
    invalid();
  stack.push({ delimiter, started: false });
}

async function* parseStream(
  raw: AsyncIterable<Uint8Array>,
): AsyncIterable<MimeStreamEvent> {
  const stack: Multipart[] = [];
  let buffer = "";
  let readingHeaders = true;
  let firstLine = false;
  let body: Body | undefined;
  for await (const block of blocks(raw)) {
    const eof = block === null;
    let searchFrom = Math.max(0, buffer.length - 3);
    buffer += block ?? "";
    while (true) {
      if (readingHeaders) {
        const empty = buffer.startsWith("\r\n");
        const end = empty ? 0 : buffer.indexOf("\r\n\r\n", searchFrom);
        if (end < 0) {
          if (buffer.length > headerLimit) limit();
          if (eof) invalid();
          break;
        }
        const length = end + (empty ? 2 : 4);
        if (length > headerLimit) limit();
        const depth = stack.length;
        if (!depth && empty) invalid();
        const headers = parseHeaders(buffer.slice(0, end));
        buffer = buffer.slice(length);
        body = startPart(headers, stack);
        firstLine = true;
        readingHeaders = false;
        yield { type: "headers", depth, headers };
      }
      const depth = stack.length;
      const match = scanBody(buffer, stack, eof, firstLine);
      if (match.count || match.next !== undefined) firstLine = false;
      const bytes = body?.decode(
        buffer.slice(0, match.count),
        eof || match.next !== undefined,
      );
      if (bytes?.length) yield { type: "data", depth, bytes };
      if (match.next === undefined) {
        buffer = buffer.slice(match.count);
        if (eof) {
          if (depth) invalid();
          body?.finish();
          if (body) yield { type: "end", depth };
        }
        break;
      }
      body?.finish();
      if (body) yield { type: "end", depth };
      body = undefined;
      if (match.close) {
        buffer = buffer.slice(match.next);
        stack.pop();
        yield { type: "end", depth: depth - 1 };
      } else {
        stack[depth - 1].started = true;
        buffer = buffer.slice(match.next + 2);
        searchFrom = 0;
        readingHeaders = true;
      }
    }
  }
}
