import { serviceError } from "./errors";
import { decodeBytes, encodeBytes } from "./bytes";
import type { ProtocolCall } from "./transport";

export interface WebSocketConnection extends AsyncIterable<
  string | Uint8Array
> {
  send(message: string | Uint8Array): Promise<void>;
  receive(): Promise<string | Uint8Array | null>;
  close(): Promise<void>;
}

export interface Services {
  readonly websocket: {
    connect(
      url: string,
      options?: { maxMessageBytes: number },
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

function connection(
  call: ProtocolCall,
  socketId: number,
  limit: number,
): WebSocketConnection {
  let closing: Promise<void> | undefined;

  async function close() {
    closing ??= call("close", { socketId }).then(() => undefined);
    return closing;
  }

  async function receive() {
    if (closing) throw serviceError("native.plugins.networkFailed");
    const value = await call<WebsocketPayload | null>("receive", { socketId });
    if (value !== null) return decode(value, limit);
    closing ??= Promise.resolve();
    return null;
  }

  return Object.freeze({
    async send(message: string | Uint8Array) {
      if (closing) throw serviceError("native.plugins.networkFailed");
      await call("send", { socketId, message: encode(message, limit) });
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
        const limit =
          options === undefined ? defaultBytes : options.maxMessageBytes;
        if (!Number.isInteger(limit) || limit < 1 || limit > maxBytes)
          throw serviceError("native.plugins.networkLimit");
        const id = await call<number>(
          "open",
          options === undefined ? { url } : { url, maxMessageBytes: limit },
        );
        if (!Number.isSafeInteger(id) || id < 1)
          throw serviceError("native.plugins.networkFailed");
        return connection(call, id, limit);
      },
    },
  };
}
