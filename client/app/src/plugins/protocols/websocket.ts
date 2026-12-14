import type { ProtocolCall } from "./transport";

export interface Services {
  readonly websocket: {
    open(url: string): Promise<number>;
    send(socketId: number, message: string | Uint8Array): Promise<void>;
    receive(socketId: number): Promise<string | Uint8Array | null>;
    close(socketId: number): Promise<void>;
  };
}

type WebsocketPayload = { text: string } | { dataBase64: string };

const maxBytes = 65536;

function checkSize(size: number) {
  if (size > maxBytes) throw new RangeError("native.plugins.networkLimit");
}

function encode(message: string | Uint8Array): WebsocketPayload {
  if (typeof message === "string") {
    checkSize(message.length);
    checkSize(new TextEncoder().encode(message).length);
    return { text: message };
  }
  if (!(message instanceof Uint8Array))
    throw new TypeError("ipc_invalid_arguments");
  checkSize(message.length);
  let binary = "";
  for (let i = 0; i < message.length; i += 8192) {
    binary += String.fromCharCode(...message.subarray(i, i + 8192));
  }
  return { dataBase64: btoa(binary) };
}

function decode(message: WebsocketPayload): string | Uint8Array {
  if ("text" in message && typeof message.text === "string") {
    checkSize(message.text.length);
    checkSize(new TextEncoder().encode(message.text).length);
    return message.text;
  }
  if ("dataBase64" in message && typeof message.dataBase64 === "string") {
    if (message.dataBase64.length > 4 * Math.ceil(maxBytes / 3))
      throw new RangeError("native.plugins.networkLimit");
    let binary: string;
    try {
      binary = atob(message.dataBase64);
    } catch {
      throw new Error("native.plugins.networkFailed");
    }
    checkSize(binary.length);
    if (btoa(binary) === message.dataBase64)
      return Uint8Array.from(binary, (char) => char.charCodeAt(0));
  }
  throw new Error("native.plugins.networkFailed");
}

export function create(call: ProtocolCall): Services {
  return {
    websocket: {
      open: (url) => call<number>("open", { url }),
      async send(socketId, message) {
        await call("send", { socketId, message: encode(message) });
      },
      async receive(socketId) {
        const value = await call<WebsocketPayload | null>("receive", {
          socketId,
        });
        return value === null ? null : decode(value);
      },
      async close(socketId) {
        await call("close", { socketId });
      },
    },
  };
}
