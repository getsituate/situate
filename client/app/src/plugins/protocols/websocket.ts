import { serviceError } from "./errors";
import { decodeBytes, encodeBytes } from "./bytes";
import { bindConnection } from "../connection-binding";
import { protocolCall, type ProtocolCall } from "./transport";

export interface WebSocketOptions {
  maxMessageBytes?: number;
  headers?: Record<string, string>;
  auth?: { type: "oauth"; connection: string };
  protocols?: readonly string[];
  connectTimeoutMs?: number;
  idleTimeoutMs?: number;
}

export type WebSocketEvent =
  | { type: "message"; data: string | Uint8Array }
  | { type: "ping" | "pong"; data: Uint8Array }
  | { type: "close"; code: number | null; reason: string };

export interface WebSocketConnection extends AsyncIterable<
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

export interface Services {
  readonly websocket: {
    connect(
      url: string,
      options?: WebSocketOptions,
    ): Promise<WebSocketConnection>;
  };
}

type WebsocketPayload =
  { text: string } | { textBase64: string } | { dataBase64: string };

const defaultBytes = 65536;
const maxBytes = 1048576;

function checkSize(size: number, limit: number) {
  if (size > limit) throw serviceError("native.plugins.networkLimit");
}

function encode(message: string | Uint8Array, limit: number): WebsocketPayload {
  if (typeof message !== "string")
    return { dataBase64: encodeBytes(message, limit) };
  checkSize(message.length, limit);
  const bytes = new TextEncoder().encode(message);
  // JSON escaping can expand a single control character to six bytes.
  if (message.length > defaultBytes)
    return {
      textBase64: encodeBytes(
        new Uint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength),
        limit,
      ),
    };
  checkSize(bytes.length, limit);
  return { text: message };
}

function decode(message: WebsocketPayload, limit: number): string | Uint8Array {
  if ("text" in message && typeof message.text === "string") {
    checkSize(message.text.length, limit);
    checkSize(new TextEncoder().encode(message.text).length, limit);
    return message.text;
  }
  if ("textBase64" in message) {
    return new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(
      decodeBytes(message.textBase64, limit),
    );
  }
  if ("dataBase64" in message) return decodeBytes(message.dataBase64, limit);
  throw serviceError("native.plugins.networkFailed");
}

type Outgoing =
  WebsocketPayload | { pingBase64: string } | { pongBase64: string };

type Incoming = Outgoing | { close: { code: number; reason: string } } | null;

function checkTimeout(value?: number) {
  if (
    value !== undefined &&
    (!Number.isInteger(value) || value < 1 || value > 86400000)
  )
    throw serviceError("native.plugins.networkLimit");
}

function connection(
  call: ProtocolCall,
  socketId: number,
  limit: number,
  protocol: string | null,
): WebSocketConnection {
  let closing: Promise<void> | undefined;
  let peerClose: WebSocketConnection["peerClose"] = null;
  let reading = false;

  async function close(code?: number, reason?: string) {
    if (closing) return closing;
    if (
      (code === undefined && reason !== undefined) ||
      (code !== undefined &&
        (!Number.isInteger(code) ||
          !(
            (code >= 1000 && code <= 1003) ||
            (code >= 1007 && code <= 1014) ||
            (code >= 3000 && code <= 4999)
          )))
    )
      throw serviceError("native.plugins.networkFailed");
    if (reason !== undefined)
      checkSize(new TextEncoder().encode(reason).length, 123);
    closing = call("close", {
      socketId,
      ...(code === undefined ? {} : { code }),
      ...(reason === undefined ? {} : { reason }),
    }).then(() => undefined);
    return closing;
  }

  async function read(
    controls: boolean,
    timeoutMs?: number,
  ): Promise<WebSocketEvent> {
    if (closing || reading) throw serviceError("native.plugins.networkFailed");
    checkTimeout(timeoutMs);
    reading = true;
    try {
      const value = await call<Incoming>("receive", {
        socketId,
        ...(controls ? { controls } : {}),
        ...(timeoutMs === undefined ? {} : { timeoutMs }),
      });
      if (value === null || "close" in value) {
        peerClose = Object.freeze(value?.close ?? { code: null, reason: "" });
        closing ??= Promise.resolve();
        return { type: "close", ...peerClose };
      }
      if ("pingBase64" in value)
        return { type: "ping", data: decodeBytes(value.pingBase64, 125) };
      if ("pongBase64" in value)
        return { type: "pong", data: decodeBytes(value.pongBase64, 125) };
      return { type: "message", data: decode(value, limit) };
    } finally {
      reading = false;
    }
  }

  async function receive(timeoutMs?: number) {
    const event = await read(false, timeoutMs);
    if (event.type === "close") return null;
    if (event.type !== "message")
      throw serviceError("native.plugins.networkFailed");
    return event.data;
  }

  async function send(message: Outgoing) {
    if (closing) throw serviceError("native.plugins.networkFailed");
    await call("send", { socketId, message });
  }

  return Object.freeze({
    protocol,
    get peerClose() {
      return peerClose;
    },
    async send(message: string | Uint8Array) {
      await send(encode(message, limit));
    },
    async ping(data = new Uint8Array()) {
      await send({ pingBase64: encodeBytes(data, 125) });
    },
    async pong(data = new Uint8Array()) {
      await send({ pongBase64: encodeBytes(data, 125) });
    },
    receiveEvent(timeoutMs?: number) {
      return read(true, timeoutMs);
    },
    receive,
    close,
    async *[Symbol.asyncIterator]() {
      let failed = false;
      try {
        for (;;) {
          const message = await receive();
          if (message === null) return;
          yield message;
        }
      } catch (error) {
        failed = true;
        throw error;
      } finally {
        if (failed) await close().catch(() => undefined);
        else await close();
      }
    },
  });
}

export function create(call: ProtocolCall): Services {
  return {
    websocket: {
      async connect(url, options) {
        checkTimeout(options?.connectTimeoutMs);
        checkTimeout(options?.idleTimeoutMs);
        const limit = options?.maxMessageBytes ?? defaultBytes;
        if (!Number.isInteger(limit) || limit < 1 || limit > maxBytes)
          throw serviceError("native.plugins.networkLimit");
        const opened = await call<
          number | { socketId: number; protocol: string }
        >("open", { ...options, url });
        const id = typeof opened === "number" ? opened : opened?.socketId;
        const protocol = typeof opened === "number" ? null : opened?.protocol;
        if (
          !Number.isSafeInteger(id) ||
          id < 1 ||
          (protocol === null
            ? options?.protocols?.length
            : !options?.protocols?.includes(protocol))
        )
          throw serviceError("native.plugins.networkFailed");
        return bindConnection(
          connection(call, id, limit, protocol),
          (request) =>
            connection(protocolCall("websocket", request), id, limit, protocol),
        );
      },
    },
  };
}
