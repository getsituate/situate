import { X509Certificate } from "node:crypto";
import { constants } from "node:fs";
import { open } from "node:fs/promises";
import { basename, dirname, join } from "node:path";

export function compareCodeUnits(a, b) {
  if (a === b) return 0;
  return a < b ? -1 : 1;
}

export function syncSocketPaths(root) {
  const parent = join(dirname(root), ".native-vm-owners", basename(root));
  const paths = {
    api: join(parent, "api.sock"),
    mail: join(parent, "mail.sock"),
  };
  if (Object.values(paths).some((path) => Buffer.byteLength(path) >= 104))
    throw new Error("Native VM synchronization socket path is too long.");
  return paths;
}

export function syncEndpoints(root, sync) {
  if (process.platform === "win32") {
    validateSyncHandoff(sync);
    return { api: sync.apiPort, mail: sync.mailPort };
  }
  const paths = syncSocketPaths(root);
  return { ...paths, pair: join(dirname(paths.api), "pair.sock") };
}

export function validateSyncHandoff(value, hosted = false) {
  const invalid = () =>
    new Error("Invalid disposable synchronization handoff.");
  if (
    !value ||
    Object.keys(value).sort(compareCodeUnits).join(",") !==
      (hosted
        ? "apiPort,ca,hostedToken,mailPort,namespace"
        : "apiPort,ca,mailPort,namespace") ||
    (hosted &&
      (value.apiPort !== 25443 ||
        typeof value.hostedToken !== "string" ||
        !/^[0-9a-f]{64}$/u.test(value.hostedToken))) ||
    ![value.apiPort, value.mailPort].every(
      (port) => Number.isInteger(port) && port > 0 && port <= 65535,
    ) ||
    value.apiPort === value.mailPort ||
    typeof value.namespace !== "string" ||
    !/^[0-9a-f]{64}$/.test(value.namespace) ||
    typeof value.ca !== "string" ||
    value.ca.length > 5464
  )
    throw invalid();
  const der = Buffer.from(value.ca, "base64");
  if (der.length > 4096 || der.toString("base64") !== value.ca) throw invalid();
  try {
    const ca = new X509Certificate(der);
    if (!ca.ca || !ca.raw.equals(der)) throw invalid();
  } catch {
    throw invalid();
  }
  return value;
}

export async function readSyncHandoff(file, hosted = false) {
  const handle = await open(
    file,
    constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK,
  );
  try {
    const info = await handle.stat();
    if (
      !info.isFile() ||
      info.nlink !== 1 ||
      info.uid !== process.getuid() ||
      (info.mode & 0o077) !== 0 ||
      info.size > 8192
    )
      throw new Error("Synchronization handoff must be a private, owned file.");
    const bytes = Buffer.alloc(8193);
    const { bytesRead } = await handle.read(bytes);
    if (bytesRead > 8192)
      throw new Error("Synchronization handoff is too large.");
    let value;
    try {
      value = JSON.parse(bytes.subarray(0, bytesRead));
    } catch {
      throw new Error("Invalid disposable synchronization handoff.");
    }
    return validateSyncHandoff(value, hosted);
  } finally {
    await handle.close();
  }
}
