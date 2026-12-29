import { createHash } from "node:crypto";
import {
  closeSync,
  constants,
  fstatSync,
  lstatSync,
  openSync,
  readdirSync,
  readFileSync,
} from "node:fs";
import { join, relative } from "node:path";

export function regularBytes(path, limit = 1048576) {
  const fd = openSync(path, constants.O_RDONLY | constants.O_NOFOLLOW);
  try {
    const stat = fstatSync(fd);
    if (!stat.isFile() || stat.size > limit || stat.nlink !== 1)
      throw new Error("Unsafe smoke input file.");
    const bytes = readFileSync(fd);
    if (bytes.length > limit)
      throw new Error("Smoke input exceeds its size limit.");
    return bytes;
  } finally {
    closeSync(fd);
  }
}

// Include names and lengths so renaming or splitting assets invalidates the build.
export function frontendDigest(dist, scope) {
  if (!lstatSync(dist).isDirectory())
    throw new Error("Expected a frontend build directory.");
  const files = [];
  for (const entry of readdirSync(dist, {
    recursive: true,
    withFileTypes: true,
  })) {
    if (entry.isDirectory()) continue;
    if (!entry.isFile()) throw new Error("Unsafe frontend build output.");
    files.push(relative(dist, join(entry.parentPath, entry.name)));
  }
  if (!files.includes("index.html")) return undefined;
  const hash = createHash("sha256").update(scope);
  files.sort((left, right) => {
    if (left === right) return 0;
    return left < right ? -1 : 1;
  });
  for (const name of files) {
    const bytes = regularBytes(join(dist, name), 64 * 1024 * 1024);
    hash.update(JSON.stringify([name, bytes.length])).update(bytes);
  }
  return hash.digest("hex");
}
