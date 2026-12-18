import { serviceError } from "./errors";
import {
  blocks,
  managedStream,
  guarded,
  decodeBytes,
  encodeBytes,
  type ByteSource,
  type ByteStream,
} from "./bytes";
import type { MimeDraft, MimeContent, MimeMailbox, MimePart } from "./outbox";
import type { ProtocolCall } from "./transport";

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

const encoder = new TextEncoder();
const headerLimit = 64 * 1024;
const transfer = "\r\nContent-Transfer-Encoding: base64\r\n\r\n";
const token = /^[!#$%&'*+.^_`|~0-9A-Za-z-]+/;

function invalid(): never {
  throw serviceError("native.plugins.mimeInvalid");
}

function limit(): never {
  throw serviceError("native.plugins.networkLimit");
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

async function* utf8(value: string) {
  while (value.length) {
    const bytes = new Uint8Array(Math.min(value.length * 3, 65536));
    const { read, written } = encoder.encodeInto(value, bytes);
    yield bytes.subarray(0, written);
    value = value.slice(read);
  }
}

async function* base64(source: ByteSource) {
  // 57 bytes encode to one 76-character line. Emit even partial lines so a
  // slow producer keeps SMTP staging alive, withholding only incomplete sextets.
  const buffer = new Uint8Array(57 * 1024);
  let used = 0;
  for await (const bytes of blocks(source)) {
    for (let i = 0; i < bytes.length;) {
      const sent = Math.floor((used * 4) / 3);
      const count = Math.min(bytes.length - i, buffer.length - used);
      buffer.set(bytes.subarray(i, i + count), used);
      i += count;
      used += count;
      const encoded = encodeBytes(buffer.subarray(0, used))
        .slice(0, Math.floor((used * 4) / 3))
        .replace(/.{76}/g, "$&\r\n");
      yield octets(encoded.slice(sent));
      buffer.copyWithin(0, used - (used % 57), used);
      used %= 57;
    }
  }
  if (used % 3)
    yield octets(
      encodeBytes(buffer.subarray(0, used)).slice(Math.floor((used * 4) / 3)),
    );
}

function mediaParameters(parameters: MimeContent["parameters"]) {
  const names = new Set<string>();
  let suffix = "";
  for (const [name, value] of Object.entries(parameters ?? {})) {
    const key = name.toLowerCase();
    if (
      key === "boundary" ||
      key.includes("*") ||
      names.has(key) ||
      name.match(token)?.[0] !== name ||
      typeof value !== "string" ||
      /[^ -~]/.test(value)
    )
      invalid();
    names.add(key);
    suffix += `; ${name}="${value.replace(/["\\]/g, "\\$&")}"`;
    if (suffix.length > 700) limit();
  }
  return suffix;
}

function filenameParameter(filename: string) {
  if (
    typeof filename !== "string" ||
    !filename ||
    filename.length > 200 ||
    encoder.encode(filename).length > 200 ||
    /[\p{Cc}\p{Cs}"/\\]/u.test(filename)
  )
    invalid();
  return /^[ -~]+$/.test(filename)
    ? `filename="${filename}"`
    : `filename*=utf-8''${encodeURIComponent(filename).replace(/['()*]/g, (c) => `%${c.charCodeAt(0).toString(16)}`)}`;
}

function attachmentHeaders({
  filename,
  contentType,
  contentId,
  parameters,
  disposition = filename === undefined ? undefined : "attachment",
}: MimeContent) {
  if (
    (disposition !== undefined &&
      disposition !== "inline" &&
      disposition !== "attachment") ||
    (contentId !== undefined &&
      (typeof contentId !== "string" ||
        contentId.length > 254 ||
        !/^[a-zA-Z0-9._+%-]+(?:@[a-zA-Z0-9.-]+)?$/.test(contentId))) ||
    typeof contentType !== "string" ||
    contentType.length > 127 ||
    contentType.includes("*") ||
    contentType.split("/").length !== 2 ||
    contentType.split("/").some((part) => part.match(token)?.[0] !== part) ||
    /^(multipart|message)\//i.test(contentType)
  )
    invalid();
  let fields = `Content-Type: ${contentType}${mediaParameters(parameters)}`;
  if (disposition) fields += `\r\nContent-Disposition: ${disposition}`;
  if (filename !== undefined) fields += `; ${filenameParameter(filename)}`;
  if (contentId) fields += `\r\nContent-ID: <${contentId}>`;
  return fields;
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

async function* canonicalBody(value: string | ByteSource) {
  const source = typeof value === "string" ? utf8(value) : blocks(value);
  let afterCR = false;
  for await (const chunk of source) {
    const bytes = new Uint8Array(chunk.length * 2);
    let used = 0;
    for (const byte of chunk) {
      if (afterCR && byte !== 10) bytes[used++] = 10;
      if (!afterCR && byte === 10) bytes[used++] = 13;
      bytes[used++] = byte;
      afterCR = byte === 13;
    }
    yield bytes.subarray(0, used);
  }
  if (afterCR) yield Uint8Array.of(10);
}

function bodyHeaders(format: "plain" | "html") {
  return `Content-Type: text/${format}; charset=utf-8${transfer}`;
}

async function* render(
  part: MimePart,
  depth: number,
  prefix: string,
): ByteStream {
  if ("multipart" in part) {
    if (depth >= 12) limit();
    const { multipart, parts } = part;
    if (
      typeof multipart !== "string" ||
      multipart.length > 100 ||
      multipart.match(token)?.[0] !== multipart ||
      multipart.includes("*")
    )
      invalid();
    // Base64 leaves cannot contain a delimiter. Siblings may reuse a boundary.
    const boundary = "=_situate_" + depth.toString(16);
    yield headerBytes(
      prefix +
        `Content-Type: multipart/${multipart}${mediaParameters(part.parameters)}; boundary="${boundary}"\r\n\r\n`,
    );
    let started = false;
    const source = Symbol.asyncIterator in parts ? guarded(parts) : parts;
    for await (const child of source) {
      yield octets(`${started ? "\r\n" : ""}--${boundary}\r\n`);
      started = true;
      yield* render(child, depth + 1, "");
    }
    if (!started) invalid();
    yield octets(`\r\n--${boundary}--`);
  } else if ("bytes" in part) {
    yield headerBytes(prefix + attachmentHeaders(part) + transfer);
    yield* base64(part.bytes);
  } else {
    const plain = "text" in part;
    yield headerBytes(prefix + bodyHeaders(plain ? "plain" : "html"));
    yield* base64(managedStream(canonicalBody(plain ? part.text : part.html)));
  }
}

function headerBytes(value: string) {
  const bytes = encoder.encode(value);
  if (bytes.length > headerLimit) limit();
  return new Uint8Array(bytes);
}

async function* mixedParts(
  body: MimePart,
  attachments: NonNullable<MimeDraft["attachments"]>,
) {
  yield body;
  yield* Symbol.asyncIterator in attachments
    ? guarded(attachments)
    : attachments;
}

function content({ body, text, html, attachments }: MimeDraft): MimePart {
  if (body !== undefined) {
    if (text !== undefined || html !== undefined || attachments !== undefined)
      invalid();
    return body;
  }
  const parts: MimePart[] = [];
  if (text !== undefined) parts.push({ text });
  if (html !== undefined) parts.push({ html });
  if (!parts.length) invalid();
  const main =
    parts.length === 1 ? parts[0] : { multipart: "alternative", parts };
  return attachments && (!Array.isArray(attachments) || attachments.length)
    ? { multipart: "mixed", parts: mixedParts(main, attachments) }
    : main;
}

export async function* compose(
  call: ProtocolCall,
  draft: MimeDraft,
): ByteStream {
  const {
    from,
    to = [],
    cc = [],
    bcc,
    replyTo,
    subject,
    messageId,
    references,
    inReplyTo,
    dateUnixSeconds,
    headers: extra,
  } = draft;
  if (
    !Array.isArray(to) ||
    !Array.isArray(cc) ||
    (bcc !== undefined && !Array.isArray(bcc)) ||
    to.length + cc.length + (bcc?.length ?? 0) > 100 ||
    typeof subject !== "string" ||
    subject.length > 512
  )
    invalid();
  const root = content(draft);
  const headers = await call<string>("composeHeaders", {
    from: mailbox(from),
    to: to.map(mailbox),
    cc: cc.map(mailbox),
    bcc: bcc?.map(mailbox),
    replyTo: replyTo && mailbox(replyTo),
    subject,
    messageId,
    references,
    inReplyTo,
    dateUnixSeconds,
    headers: extra,
  });
  if (
    typeof headers !== "string" ||
    !headers.endsWith("\r\n") ||
    headers.includes("\r\n\r\n")
  )
    invalid();
  yield* render(root, 0, headers);
  yield octets("\r\n");
}

function trimTrailingSpacesAndTabs(value: string) {
  let end = value.length;
  while (end && (value[end - 1] === " " || value[end - 1] === "\t")) end--;
  return value.slice(0, end);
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
    headers.push({
      name: line.slice(0, colon).toLowerCase(),
      value: trimTrailingSpacesAndTabs(value).replace(/^[ \t]+/, ""),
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
    const decoded = decodeBytes(complete, 32768, "native.plugins.mimeInvalid");
    this.padded = complete.endsWith("=") || this.padded;
    return decoded;
  }

  finish() {
    if (this.carry) invalid();
  }
}

async function* fragments(raw: ByteSource) {
  for await (const bytes of blocks(raw)) {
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
    const line = trimTrailingSpacesAndTabs(
      buffer.slice(start, end < 0 ? undefined : end),
    );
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

export async function* parseStream(
  raw: ByteSource,
): AsyncIterable<MimeStreamEvent> {
  const stack: Multipart[] = [];
  let buffer = "";
  let readingHeaders = true;
  let firstLine = false;
  let body: Body | undefined;
  for await (const block of fragments(raw)) {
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
