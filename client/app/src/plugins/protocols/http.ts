import type { ProtocolCall } from "./transport";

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
  | "UNLOCK";

export type HttpMethod =
  "GET" | "HEAD" | "OPTIONS" | "PROPFIND" | "REPORT" | HttpWriteMethod;

export interface HttpOptions {
  url: string;
  method?: HttpMethod;
  headers?: Record<string, string>;
  followSameOrigin?: boolean;
}

export interface HttpMetadata {
  status: number;
  headers: Record<string, string[]>;
}

export interface Services {
  readonly http: {
    request(
      input: HttpOptions & { body?: string },
    ): Promise<HttpMetadata & { body: string }>;
    requestBytes(
      input: HttpOptions & { body?: Uint8Array },
    ): Promise<HttpMetadata & { body: Uint8Array }>;
    openDownload(
      input: HttpOptions & { body?: string },
    ): Promise<HttpMetadata & { id: string }>;
    read(id: string): Promise<Uint8Array | null>;
    openUpload(input: {
      url: string;
      method: HttpWriteMethod;
      headers?: Record<string, string>;
      size: number;
    }): Promise<string>;
    streamUpload(
      input: {
        url: string;
        method: HttpWriteMethod;
        headers?: Record<string, string>;
      },
      source: AsyncIterable<Uint8Array>,
    ): Promise<HttpMetadata & { body: Uint8Array }>;
    write(id: string, chunk: Uint8Array): Promise<void>;
    finish(id: string): Promise<HttpMetadata & { body: Uint8Array }>;
    abort(id: string): Promise<void>;
  };
}

const limit = 1024 * 1024;

function encode(bytes: Uint8Array): string {
  if (!(bytes instanceof Uint8Array))
    throw new TypeError("ipc_invalid_arguments");
  if (bytes.length > limit) throw new RangeError("native.plugins.networkLimit");
  let binary = "";
  for (let i = 0; i < bytes.length; i += 8192) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 8192));
  }
  return btoa(binary);
}

function decode(value: string): Uint8Array {
  if (typeof value !== "string" || value.length > 4 * Math.ceil(limit / 3))
    throw new Error("native.plugins.networkFailed");
  let binary: string;
  try {
    binary = atob(value);
  } catch {
    throw new Error("native.plugins.networkFailed");
  }
  if (binary.length > limit || btoa(binary) !== value)
    throw new Error("native.plugins.networkFailed");
  return Uint8Array.from(binary, (char) => char.charCodeAt(0));
}

async function nextBlock(iterator: AsyncIterator<Uint8Array>) {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([
      iterator.next(),
      new Promise<never>((_, reject) => {
        timer = setTimeout(
          () => reject(new Error("native.plugins.httpUncertain")),
          30_000,
        );
      }),
    ]);
  } finally {
    clearTimeout(timer);
  }
}

type BinaryResponse = HttpMetadata & { body: string };

function decoded({ status, headers, body }: BinaryResponse) {
  return { status, headers, body: decode(body) };
}

export function create(call: ProtocolCall): Services {
  async function binary(action: string, input: unknown) {
    return decoded(await call<BinaryResponse>(action, input));
  }
  return {
    http: {
      request: (input) => call("request", input),
      async requestBytes({ body, ...options }) {
        return binary(
          "requestBytes",
          body === undefined ? options : { ...options, body: encode(body) },
        );
      },
      openDownload: (input) => call("openDownload", input),
      async read(id) {
        const chunk = await call<string | null>("read", { id });
        return chunk === null ? null : decode(chunk);
      },
      openUpload: (input) => call("openUpload", input),
      async streamUpload(input, source) {
        if (typeof source?.[Symbol.asyncIterator] !== "function")
          throw new TypeError("ipc_invalid_arguments");
        const id = await call<string>("openStream", input);
        let iterator: AsyncIterator<Uint8Array> | undefined;
        try {
          iterator = source[Symbol.asyncIterator]();
          while (true) {
            const step = await nextBlock(iterator);
            if (step.done) {
              iterator = undefined;
              break;
            }
            const bytes = step.value;
            if (!(bytes instanceof Uint8Array) || bytes.byteLength === 0)
              throw new TypeError("ipc_invalid_arguments");
            for (let offset = 0; offset < bytes.length; offset += limit) {
              const chunk = encode(bytes.subarray(offset, offset + limit));
              const response = await call<BinaryResponse | null>(
                "writeStream",
                {
                  id,
                  chunk,
                },
              );
              if (response !== null) return decoded(response);
            }
          }
        } catch (error) {
          await call("abort", { id }).catch(() => undefined);
          throw error;
        } finally {
          // A generator queues return() behind an outstanding next().
          if (iterator)
            void Promise.resolve()
              .then(() => iterator?.return?.())
              .catch(() => undefined);
        }
        return binary("finishStream", { id });
      },
      async write(id, chunk) {
        await call("write", { id, chunk: encode(chunk) });
      },
      finish: (id) => binary("finish", { id }),
      async abort(id) {
        await call("abort", { id });
      },
    },
  };
}
