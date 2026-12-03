const compact = (id: string) => id.replaceAll("-", "");
const grouped = (id: string) => id.match(/.{1,4}/gu)?.join(" ") ?? "";

export function fullReference(id: string) {
  return grouped(compact(id));
}

export function shortReference(id: string, ids: readonly string[]) {
  const value = compact(id);
  const others = ids.filter((other) => other !== id).map(compact);
  let length = 8;
  while (
    length < value.length &&
    others.some((other) => other.endsWith(value.slice(-length)))
  ) {
    length += 4;
  }
  return grouped(value.slice(-length));
}

export function requestReference(id: readonly number[]) {
  return id.map((byte) => byte.toString(16).padStart(2, "0")).join("");
}
