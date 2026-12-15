import { bindConnection, type ConnectionRequest } from "./connection-binding";
import { serviceError } from "./protocols/errors";
import type {
  PluginHostServices,
  PluginSocket,
  PluginSocketAddress,
  PluginTlsOptions,
} from "./types";
import { blockSize, decodeBytes, encodeBytes } from "./protocols/bytes";

function deadline(timeoutMs?: number) {
  if (timeoutMs === undefined) return {};
  if (!Number.isInteger(timeoutMs) || timeoutMs < 1 || timeoutMs > 86_400_000)
    throw serviceError("ipc_invalid_arguments");
  return { timeoutMs };
}

function tlsOptions({ alpnProtocols, clientIdentity }: PluginTlsOptions) {
  const options: PluginTlsOptions = {};
  if (alpnProtocols !== undefined) {
    if (
      !Array.isArray(alpnProtocols) ||
      alpnProtocols.some((p) => typeof p !== "string")
    )
      throw serviceError("ipc_invalid_arguments");
    options.alpnProtocols = [...alpnProtocols];
  }
  if (clientIdentity !== undefined) {
    const { certificateCredential, privateKeyCredential } = clientIdentity;
    if (
      typeof certificateCredential !== "string" ||
      typeof privateKeyCredential !== "string"
    )
      throw serviceError("ipc_invalid_arguments");
    options.clientIdentity = { certificateCredential, privateKeyCredential };
  }
  return options;
}

type Negotiation = { alpnProtocol?: string | null };

function negotiated(result: Negotiation, options: PluginTlsOptions) {
  const protocol = result.alpnProtocol ?? null;
  if (protocol !== null && !options.alpnProtocols?.includes(protocol))
    throw serviceError("native.plugins.tlsFailed");
  return protocol;
}

function socketCaller(request: ConnectionRequest, signal: AbortSignal) {
  async function call<T>(input: Record<string, unknown>) {
    const result = await request<T>(input);
    if (signal.aborted && input.operation === "socketWrite")
      throw serviceError("native.plugins.hostCancelled", "unknown");
    signal.throwIfAborted();
    return result;
  }
  return call;
}

export function binaryNetwork(
  request: <T>(request: Record<string, unknown>) => Promise<T>,
  signal: AbortSignal,
): Omit<PluginHostServices["network"], "request"> {
  const call = socketCaller(request, signal);

  async function connect(
    address: PluginSocketAddress & PluginTlsOptions,
    tls: boolean,
  ) {
    const options = tls ? tlsOptions(address) : {};
    const result = await call<Negotiation & { socketId: string }>({
      operation: "socketConnect",
      host: address.host,
      port: address.port,
      tls,
      ...deadline(address.timeoutMs),
      ...options,
    });
    const { socketId } = result;
    if (typeof socketId !== "string" || !socketId)
      throw serviceError("native.plugins.networkFailed");
    const state = { socketId, tls, alpnProtocol: negotiated(result, options) };
    return bindConnection(
      socketHandle(request, signal, state),
      (next, nextSignal) => socketHandle(next, nextSignal, state),
    );
  }

  return {
    connectTcp: (address) => connect(address, false),
    connectTls: (address) => connect(address, true),
  };
}

function socketHandle(
  request: ConnectionRequest,
  signal: AbortSignal,
  state: { socketId: string; tls: boolean; alpnProtocol: string | null },
) {
  const { socketId } = state;
  const call = socketCaller(request, signal);
  let closing: Promise<void> | undefined;
  let reading = false;
  let writing = false;
  let upgrading = false;
  let failed = false;

  function requireOpen(busy: boolean) {
    if (closing || failed || upgrading || busy)
      throw serviceError("native.plugins.networkFailed");
  }

  return Object.freeze<PluginSocket>({
    get alpnProtocol() {
      return state.alpnProtocol;
    },
    async startTls(input = {}) {
      requireOpen(reading || writing || state.tls);
      upgrading = true;
      try {
        const options = tlsOptions(input);
        const result = await call<Negotiation>({
          operation: "socketStartTls",
          socketId,
          ...deadline(input.timeoutMs),
          ...options,
        });
        state.alpnProtocol = negotiated(result, options);
        state.tls = true;
        return state.alpnProtocol;
      } catch (error) {
        failed = true;
        throw error;
      } finally {
        upgrading = false;
      }
    },
    async read(maxBytes, timeoutMs) {
      requireOpen(reading);
      if (!Number.isInteger(maxBytes) || maxBytes <= 0)
        throw serviceError("ipc_invalid_arguments");
      if (maxBytes > blockSize)
        throw serviceError("native.plugins.networkLimit");
      reading = true;
      try {
        const { dataBase64 } = await call<{ dataBase64: string | null }>({
          operation: "socketRead",
          socketId,
          maxBytes,
          ...deadline(timeoutMs),
        });
        return dataBase64 === null ? null : decodeBytes(dataBase64, maxBytes);
      } finally {
        reading = false;
      }
    },
    async write(bytes, timeoutMs) {
      requireOpen(writing);
      const input = {
        operation: "socketWrite",
        socketId,
        dataBase64: encodeBytes(bytes),
        ...deadline(timeoutMs),
      };
      writing = true;
      try {
        await call(input);
      } catch (error) {
        failed = true;
        throw error;
      } finally {
        writing = false;
      }
    },
    async close() {
      closing ??= call<null>({ operation: "socketClose", socketId }).then(
        () => undefined,
      );
      return closing;
    },
  });
}
