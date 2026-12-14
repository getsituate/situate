import type {
  PluginHostServices,
  PluginSocket,
  PluginSocketAddress,
} from "./types";

const byteLimit = 1024 * 1024;

function encode(bytes: Uint8Array): string {
  if (!(bytes instanceof Uint8Array))
    throw new TypeError("ipc_invalid_arguments");
  if (bytes.length > byteLimit)
    throw new RangeError("native.plugins.networkLimit");
  let binary = "";
  for (let i = 0; i < bytes.length; i += 8192) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 8192));
  }
  return btoa(binary);
}

function decode(value: string, limit = byteLimit): Uint8Array {
  if (typeof value !== "string")
    throw new Error("native.plugins.networkFailed");
  if (value.length > 4 * Math.ceil(limit / 3))
    throw new RangeError("native.plugins.networkLimit");
  let binary: string;
  try {
    binary = atob(value);
  } catch {
    throw new Error("native.plugins.networkFailed");
  }
  if (binary.length > limit)
    throw new RangeError("native.plugins.networkLimit");
  // atob also accepts missing padding, whitespace and nonzero padding bits.
  if (btoa(binary) !== value) throw new Error("native.plugins.networkFailed");
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < bytes.length; i++) bytes[i] = binary.charCodeAt(i);
  return bytes;
}

export function binaryNetwork(
  request: <T>(request: Record<string, unknown>) => Promise<T>,
  signal: AbortSignal,
): Omit<PluginHostServices["network"], "request"> {
  async function call<T>(input: Record<string, unknown>) {
    const result = await request<T>(input);
    signal.throwIfAborted();
    return result;
  }

  async function connect({ host, port }: PluginSocketAddress, tls: boolean) {
    const { socketId } = await call<{ socketId: string }>({
      operation: "socketConnect",
      host,
      port,
      tls,
    });
    if (typeof socketId !== "string" || !socketId)
      throw new Error("native.plugins.networkFailed");
    let closing: Promise<void> | undefined;
    return Object.freeze<PluginSocket>({
      async read(maxBytes) {
        if (closing) throw new Error("native.plugins.networkFailed");
        if (!Number.isInteger(maxBytes) || maxBytes <= 0)
          throw new RangeError("ipc_invalid_arguments");
        if (maxBytes > byteLimit)
          throw new RangeError("native.plugins.networkLimit");
        const { dataBase64 } = await call<{ dataBase64: string | null }>({
          operation: "socketRead",
          socketId,
          maxBytes,
        });
        return dataBase64 === null ? null : decode(dataBase64, maxBytes);
      },
      async write(bytes) {
        if (closing) throw new Error("native.plugins.networkFailed");
        await call({
          operation: "socketWrite",
          socketId,
          dataBase64: encode(bytes),
        });
      },
      async close() {
        closing ??= call<null>({ operation: "socketClose", socketId }).then(
          () => undefined,
        );
        return closing;
      },
    });
  }

  return {
    async requestBytes({ url, method = "GET", headers, body }) {
      const { status, bodyBase64 } = await call<{
        status: number;
        bodyBase64: string;
      }>({
        operation: "httpBytes",
        url,
        method,
        ...(headers === undefined ? {} : { headers }),
        ...(body === undefined ? {} : { bodyBase64: encode(body) }),
      });
      return { status, body: decode(bodyBase64) };
    },
    connectTcp: (address) => connect(address, false),
    connectTls: (address) => connect(address, true),
  };
}
