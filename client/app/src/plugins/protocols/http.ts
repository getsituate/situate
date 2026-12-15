import { serviceError } from "./errors";
import {
  blocks,
  managedStream,
  isBytes,
  collectBytes,
  blockSize,
  decodeBytes,
  encodeBytes,
  type ByteSource,
  type ByteStream,
} from "./bytes";
import { bindConnection } from "../connection-binding";
import { protocolCall, type ProtocolCall } from "./transport";

export type HttpWriteMethod =
  | "POST"
  | "PUT"
  | "PATCH"
  | "DELETE"
  | "PROPPATCH"
  | "MKCOL"
  | "MKCALENDAR"
  | "COPY"
  | "MOVE"
  | "LOCK"
  | "UNLOCK"
  | "ACL"
  | "BIND"
  | "REBIND"
  | "UNBIND"
  | "MKREDIRECTREF"
  | "UPDATEREDIRECTREF"
  | "ORDERPATCH"
  | "VERSION-CONTROL"
  | "CHECKOUT"
  | "CHECKIN"
  | "UNCHECKOUT"
  | "UPDATE"
  | "LABEL"
  | "MERGE"
  | "MKWORKSPACE"
  | "MKACTIVITY"
  | "BASELINE-CONTROL";

export type HttpMethod =
  | "GET"
  | "HEAD"
  | "OPTIONS"
  | "PROPFIND"
  | "REPORT"
  | "SEARCH"
  | HttpWriteMethod
  | (string & {});

export interface HttpOptions {
  url: string;
  method?: HttpMethod;
  headers?: Record<string, string>;
  followSameOrigin?: boolean;
  idleTimeoutMs?: number;
  auth?: { type: "oauth"; connection: string };
  body?: string | ByteSource;
  uploadMode?: "direct" | "staged";
}

export interface HttpResponse {
  readonly status: number;
  readonly ok: boolean;
  readonly headers: Record<string, string[]>;
  readonly body: ByteStream;
  text(): Promise<string>;
  bytes(): Promise<Uint8Array>;
  json(): Promise<unknown>;
  close(): Promise<void>;
}

export interface Services {
  readonly http: {
    request(input: HttpOptions): Promise<HttpResponse>;
  };
}

type Download = Pick<HttpResponse, "status" | "headers"> & { id: string };

function response(
  call: ProtocolCall,
  { id, status, headers }: Download,
): HttpResponse {
  let claimed = false;
  let closed: Promise<void> | undefined;
  function close() {
    return (closed ??= call("abort", { id }).then(() => undefined));
  }

  async function* read() {
    try {
      while (!closed) {
        const chunk = await call<string | null>("read", { id });
        if (closed) throw serviceError("native.plugins.hostCancelled");
        if (chunk === null) {
          closed = Promise.resolve();
          return;
        }
        if (chunk === "") throw serviceError("native.plugins.networkFailed");
        yield decodeBytes(chunk);
      }
      throw serviceError("native.plugins.hostCancelled");
    } catch (error) {
      await close().catch(() => undefined);
      throw error;
    }
  }

  const body: ByteStream = {
    [Symbol.asyncIterator]() {
      if (claimed || closed) throw serviceError("ipc_invalid_arguments");
      claimed = true;
      const reader = read();
      return {
        next: () => reader.next(),
        async return() {
          await close();
          return { done: true, value: undefined };
        },
      };
    },
  };

  const bytes = () => collectBytes(body);

  async function text() {
    const data = await bytes();
    try {
      return new TextDecoder("utf-8", { fatal: true }).decode(data);
    } catch {
      throw serviceError("native.plugins.formatInvalid");
    }
  }

  const handle: HttpResponse = {
    status,
    ok: status >= 200 && status < 300,
    headers,
    body: managedStream(body),
    bytes,
    text,
    async json() {
      const content = await text();
      try {
        return JSON.parse(content);
      } catch {
        throw serviceError("native.plugins.formatInvalid");
      }
    },
    close,
  };
  return bindConnection(handle, (request) =>
    response(protocolCall("http", request), { id, status, headers }),
  );
}

export function create(call: ProtocolCall): Services {
  async function upload(
    input: HttpOptions,
    source: ByteSource,
    staged: boolean,
  ) {
    let id: string | undefined;
    const open = () =>
      call<string>(staged ? "openUpload" : "openStream", input);
    try {
      for await (const block of blocks(source)) {
        id ??= await open();
        const early = await call<Download | null>(
          staged ? "write" : "writeStream",
          { id, chunk: encodeBytes(block) },
        );
        if (early !== null) return early;
      }
      id ??= await open();
      return await call<Download>(staged ? "finish" : "finishStream", { id });
    } catch (error) {
      if (id !== undefined) {
        try {
          await call("abort", { id });
        } catch (cleanup) {
          if (
            cleanup instanceof Error &&
            "outcome" in cleanup &&
            cleanup.outcome === "unknown"
          )
            throw cleanup;
        }
      }
      throw error;
    }
  }

  return {
    http: {
      async request({
        url,
        method,
        headers,
        auth,
        followSameOrigin,
        idleTimeoutMs,
        body,
        uploadMode,
      }) {
        const target = {
          url,
          ...(method !== undefined && { method }),
          ...(idleTimeoutMs !== undefined && { idleTimeoutMs }),
          ...(headers !== undefined && { headers }),
          ...(auth !== undefined && { auth }),
        };
        if (
          (idleTimeoutMs !== undefined &&
            (!Number.isInteger(idleTimeoutMs) ||
              idleTimeoutMs < 1 ||
              idleTimeoutMs > 3_600_000)) ||
          (method !== undefined &&
            (typeof method !== "string" ||
              !/^[!#$%&'*+.^_`|~0-9A-Za-z-]+$/.test(method) ||
              /^(CONNECT|TRACE|TRACK|PRI)$/i.test(method)))
        )
          throw serviceError("ipc_invalid_arguments");
        const source =
          typeof body === "string" ? new TextEncoder().encode(body) : body;
        if (
          (uploadMode !== undefined &&
            uploadMode !== "direct" &&
            uploadMode !== "staged") ||
          (source !== undefined && (!method || /^(GET|HEAD)$/i.test(method)))
        )
          throw serviceError("ipc_invalid_arguments");
        if (
          source === undefined ||
          (isBytes(source) && source.length <= blockSize)
        ) {
          return response(
            call,
            await call<Download>("openDownload", {
              ...target,
              ...(followSameOrigin !== undefined && { followSameOrigin }),
              ...(source !== undefined && { bodyBase64: encodeBytes(source) }),
            }),
          );
        }
        if (followSameOrigin) throw serviceError("ipc_invalid_arguments");
        return response(
          call,
          await upload(target, source, uploadMode === "staged"),
        );
      },
    },
  };
}
