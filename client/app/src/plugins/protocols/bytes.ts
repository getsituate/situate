import { serviceError } from "./errors";

// Only SDK iterators with their own progress deadlines may wait longer
// than a normal producer pull. Activity on other streams is unrelated.
const managed = new WeakSet<object>();

export function managedStream<T extends ByteStream>(source: T): T {
  managed.add(source);
  return source;
}

async function withinIdle<T>(work: Promise<T>, expired?: () => void) {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([
      work,
      new Promise<never>((_, reject) => {
        timer = setTimeout(() => {
          expired?.();
          reject(serviceError("native.plugins.protocolTimeout"));
        }, 30_000);
      }),
    ]);
  } finally {
    clearTimeout(timer);
  }
}

export async function* guarded<T>(source: AsyncIterable<T>): AsyncGenerator<T> {
  if (typeof source?.[Symbol.asyncIterator] !== "function")
    throw serviceError("ipc_invalid_arguments");
  if (managed.has(source)) {
    yield* source;
    return;
  }
  const iterator = source[Symbol.asyncIterator]();
  let done = false;
  let timedOut = false;
  try {
    while (true) {
      const step = await withinIdle(iterator.next(), () => {
        timedOut = true;
      });
      if (step.done) {
        done = true;
        return;
      }
      yield step.value;
    }
  } finally {
    if (!done) {
      // A stalled generator queues return() behind its outstanding next().
      const close = Promise.resolve().then(() => iterator.return?.());
      if (timedOut) void close.catch(() => undefined);
      else await withinIdle(close).catch(() => undefined);
    }
  }
}

export async function collectBytes(source: ByteSource) {
  const buffer = new Uint8Array(blockSize);
  let length = 0;
  for await (const chunk of blocks(source)) {
    if (chunk.length > blockSize - length)
      throw serviceError("native.plugins.networkLimit");
    buffer.set(chunk, length);
    length += chunk.length;
  }
  return buffer.slice(0, length);
}

export type ByteStream = AsyncIterable<Uint8Array>;
export type ByteSource = Uint8Array | ByteStream;
export const blockSize = 1024 * 1024;

export function isBytes(value: unknown): value is Uint8Array {
  return (
    ArrayBuffer.isView(value) &&
    Object.prototype.toString.call(value) === "[object Uint8Array]"
  );
}

export function encodeBytes(bytes: Uint8Array, limit = blockSize): string {
  if (!isBytes(bytes)) throw serviceError("ipc_invalid_arguments");
  if (bytes.length > limit) throw serviceError("native.plugins.networkLimit");
  let binary = "";
  for (let i = 0; i < bytes.length; i += 8192) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 8192));
  }
  return btoa(binary);
}

export function decodeBytes(
  value: string,
  limit = blockSize,
  invalid = "native.plugins.networkFailed",
): Uint8Array {
  if (typeof value !== "string") throw serviceError(invalid);
  if (value.length > 4 * Math.ceil(limit / 3))
    throw serviceError("native.plugins.networkLimit");
  let binary: string;
  try {
    binary = atob(value);
  } catch {
    throw serviceError(invalid);
  }
  if (binary.length > limit) throw serviceError("native.plugins.networkLimit");
  if (btoa(binary) !== value) throw serviceError(invalid);
  return Uint8Array.from(binary, (char) => char.charCodeAt(0));
}

export async function* blocks(source: ByteSource): ByteStream {
  const split = function* (bytes: Uint8Array) {
    for (let offset = 0; offset < bytes.length; offset += blockSize)
      yield bytes.subarray(offset, offset + blockSize);
  };
  if (isBytes(source)) {
    yield* split(source);
    return;
  }
  for await (const chunk of guarded(source)) {
    if (!isBytes(chunk) || chunk.length === 0)
      throw serviceError("ipc_invalid_arguments");
    yield* split(chunk);
  }
}
