import type { ProtocolCall } from "./transport";

export interface Services {
  readonly websocket: {
    open(url: string, options?: { maxMessageBytes: number }): Promise<number>;
    send(socketId: number, message: string | Uint8Array): Promise<void>;
    receive(socketId: number): Promise<string | Uint8Array | null>;
    close(socketId: number): Promise<void>;
  };
}

type WebsocketPayload =
  { text: string } | { textBase64: string } | { dataBase64: string };

const defaultBytes = 65536;
const maxBytes = 1048576;

function checkSize(size: number, limit: number) {
  if (size > limit) throw new RangeError("native.plugins.networkLimit");
}

function checkText(text: string, limit: number) {
  checkSize(text.length, limit);
  checkSize(new TextEncoder().encode(text).length, limit);
}

function encode(message: string | Uint8Array, limit: number): WebsocketPayload {
  const text = typeof message === "string";
  if (text) {
    checkSize(message.length, limit);
    if (message.length <= defaultBytes) {
      checkText(message, limit);
      return { text: message };
    }
  } else if (!(message instanceof Uint8Array))
    throw new TypeError("ipc_invalid_arguments");
  // JSON escaping can expand a single control character to six bytes.
  const bytes = text ? new TextEncoder().encode(message) : message;
  checkSize(bytes.length, limit);
  let binary = "";
  for (let i = 0; i < bytes.length; i += 8192) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 8192));
  }
  return text ? { textBase64: btoa(binary) } : { dataBase64: btoa(binary) };
}

function decode(message: WebsocketPayload, limit: number): string | Uint8Array {
  if ("text" in message && typeof message.text === "string") {
    checkText(message.text, limit);
    return message.text;
  }
  if ("textBase64" in message) {
    return new TextDecoder("utf-8", { fatal: true, ignoreBOM: true }).decode(
      decodeBytes(message.textBase64, limit),
    );
  }
  if ("dataBase64" in message) return decodeBytes(message.dataBase64, limit);
  throw new Error("native.plugins.networkFailed");
}

function decodeBytes(encoded: string, limit: number) {
  if (typeof encoded !== "string")
    throw new Error("native.plugins.networkFailed");
  checkSize(encoded.length, 4 * Math.ceil(limit / 3));
  let binary: string;
  try {
    binary = atob(encoded);
  } catch {
    throw new Error("native.plugins.networkFailed");
  }
  checkSize(binary.length, limit);
  if (btoa(binary) !== encoded) throw new Error("native.plugins.networkFailed");
  return Uint8Array.from(binary, (char) => char.charCodeAt(0));
}

export function create(call: ProtocolCall): Services {
  const limits = new Map<number, number>();
  return {
    websocket: {
      async open(url, options) {
        if (options === undefined) return call<number>("open", { url });
        const { maxMessageBytes } = options;
        if (
          !Number.isInteger(maxMessageBytes) ||
          maxMessageBytes < 1 ||
          maxMessageBytes > maxBytes
        )
          throw new RangeError("native.plugins.networkLimit");
        const id = await call<number>("open", { url, maxMessageBytes });
        limits.set(id, maxMessageBytes);
        return id;
      },
      async send(socketId, message) {
        const payload = encode(message, limits.get(socketId) ?? defaultBytes);
        try {
          await call("send", { socketId, message: payload });
        } catch (error) {
          limits.delete(socketId);
          throw error;
        }
      },
      async receive(socketId) {
        try {
          const value = await call<WebsocketPayload | null>("receive", {
            socketId,
          });
          if (value !== null)
            return decode(value, limits.get(socketId) ?? defaultBytes);
          limits.delete(socketId);
          return null;
        } catch (error) {
          limits.delete(socketId);
          throw error;
        }
      },
      async close(socketId) {
        limits.delete(socketId);
        await call("close", { socketId });
      },
    },
  };
}
