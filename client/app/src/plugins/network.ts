import { serviceError } from "./protocols/errors";
import type {
  PluginHostServices,
  PluginSocket,
  PluginSocketAddress,
} from "./types";

import { blockSize, decodeBytes, encodeBytes } from "./protocols/bytes";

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
      throw serviceError("native.plugins.networkFailed");
    let closing: Promise<void> | undefined;
    return Object.freeze<PluginSocket>({
      async read(maxBytes) {
        if (closing) throw serviceError("native.plugins.networkFailed");
        if (!Number.isInteger(maxBytes) || maxBytes <= 0)
          throw serviceError("ipc_invalid_arguments");
        if (maxBytes > blockSize)
          throw serviceError("native.plugins.networkLimit");
        const { dataBase64 } = await call<{ dataBase64: string | null }>({
          operation: "socketRead",
          socketId,
          maxBytes,
        });
        return dataBase64 === null ? null : decodeBytes(dataBase64, maxBytes);
      },
      async write(bytes) {
        if (closing) throw serviceError("native.plugins.networkFailed");
        await call({
          operation: "socketWrite",
          socketId,
          dataBase64: encodeBytes(bytes),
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
    connectTcp: (address) => connect(address, false),
    connectTls: (address) => connect(address, true),
  };
}
