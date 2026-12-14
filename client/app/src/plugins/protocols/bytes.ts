export type ByteStream = AsyncIterable<Uint8Array>;
export type ByteSource = Uint8Array | ByteStream;
export const blockSize = 1024 * 1024;

export function encodeBytes(bytes: Uint8Array, limit = blockSize): string {
  if (!(bytes instanceof Uint8Array))
    throw new TypeError("ipc_invalid_arguments");
  if (bytes.length > limit) throw new RangeError("native.plugins.networkLimit");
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
  if (typeof value !== "string") throw new Error(invalid);
  if (value.length > 4 * Math.ceil(limit / 3))
    throw new RangeError("native.plugins.networkLimit");
  let binary: string;
  try {
    binary = atob(value);
  } catch {
    throw new Error(invalid);
  }
  if (binary.length > limit)
    throw new RangeError("native.plugins.networkLimit");
  if (btoa(binary) !== value) throw new Error(invalid);
  return Uint8Array.from(binary, (char) => char.charCodeAt(0));
}

export async function* blocks(source: ByteSource): ByteStream {
  const split = function* (bytes: Uint8Array) {
    for (let offset = 0; offset < bytes.length; offset += blockSize)
      yield bytes.subarray(offset, offset + blockSize);
  };
  if (source instanceof Uint8Array) {
    yield* split(source);
    return;
  }
  if (typeof source?.[Symbol.asyncIterator] !== "function")
    throw new TypeError("ipc_invalid_arguments");
  for await (const chunk of source) {
    if (!(chunk instanceof Uint8Array) || chunk.length === 0)
      throw new TypeError("ipc_invalid_arguments");
    yield* split(chunk);
  }
}
