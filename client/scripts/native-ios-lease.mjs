import { createHash, randomUUID } from "node:crypto";
import {
  closeSync,
  constants,
  existsSync,
  fstatSync,
  fsyncSync,
  linkSync,
  lstatSync,
  mkdirSync,
  openSync,
  readdirSync,
  readSync,
  realpathSync,
  renameSync,
  unlinkSync,
  writeFileSync,
} from "node:fs";
import { userInfo } from "node:os";
import { basename, dirname, join } from "node:path";

export const BUNDLE = "dev.situate.client.smoke";
const UUID = /^[0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12}$/i;
const SHA256 = /^[a-f0-9]{64}$/;
const EXECUTABLE = /^[a-zA-Z0-9][a-zA-Z0-9._ -]{0,127}$/;
const JOURNAL_FIELDS = [
  "version",
  "simulatorId",
  "bundleId",
  "runId",
  "supervisor",
  "artifact",
  "containers",
  "phase",
];

function exact(value, fields) {
  return (
    value &&
    Object.keys(value).length === fields.length &&
    fields.every((key) => Object.hasOwn(value, key))
  );
}

function reject(message, cause) {
  throw Object.assign(new Error(message, { cause }), {
    code: "ios-managed-simulator",
  });
}

function verifyDirectory(path, mask) {
  const info = lstatSync(path);
  if (!info.isDirectory() || info.uid !== process.getuid() || info.mode & mask)
    reject("The iOS simulator state directory must be private and owned.");
}

function directory(home, create) {
  home = realpathSync(home);
  verifyDirectory(home, 0o022);
  let path = home;
  for (const name of [".situate-coordination", "ios-simulator"]) {
    path = join(path, name);
    if (create) {
      try {
        mkdirSync(path, { mode: 0o700 });
        syncDirectory(join(path, ".."));
      } catch (error) {
        if (error.code !== "EEXIST") throw error;
      }
    }
    try {
      verifyDirectory(path, 0o077);
    } catch (error) {
      if (!create && error.code === "ENOENT") return null;
      throw error;
    }
  }
  return path;
}

function syncDirectory(path) {
  const fd = openSync(path, constants.O_RDONLY | constants.O_DIRECTORY);
  try {
    fsyncSync(fd);
  } finally {
    closeSync(fd);
  }
}

function publicationPrefix(name) {
  return `${name}.pending-`;
}

// A process can stop after publishing the link and before unlinking its staging name.
function hasPublicationLink(path, fd, info) {
  const dir = dirname(path);
  const prefix = publicationPrefix(basename(path));
  for (const name of readdirSync(dir)) {
    if (!name.startsWith(prefix) || !UUID.test(name.slice(prefix.length)))
      continue;
    try {
      const entry = lstatSync(join(dir, name));
      if (entry.dev === info.dev && entry.ino === info.ino) return true;
    } catch (error) {
      if (error.code !== "ENOENT") throw error;
    }
  }
  return fstatSync(fd).nlink === 1;
}

function privateJson(path, exclusive = false) {
  let fd;
  try {
    fd = openSync(
      path,
      constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK,
    );
  } catch (error) {
    if (error.code === "ENOENT") return null;
    throw error;
  }
  try {
    const info = fstatSync(fd);
    if (
      !info.isFile() ||
      info.uid !== process.getuid() ||
      info.mode & 0o077 ||
      info.size > 4096 ||
      (info.nlink !== 1 &&
        !(exclusive && info.nlink === 2 && hasPublicationLink(path, fd, info)))
    )
      reject("The iOS simulator state file is unsafe.");
    const buffer = Buffer.alloc(4097);
    const count = readSync(fd, buffer);
    if (count !== info.size)
      reject("The iOS simulator state file changed while reading it.");
    try {
      const value = JSON.parse(buffer.toString("utf8", 0, count));
      if (!value || typeof value !== "object")
        throw new Error("Expected an object");
      return value;
    } catch (error) {
      reject("The iOS simulator state file is invalid.", error);
    }
  } finally {
    closeSync(fd);
  }
}

export function savePrivateJson(path, name, value, exclusive = false) {
  const staging = exclusive
    ? `${publicationPrefix(name)}${randomUUID()}`
    : `.${randomUUID()}.tmp`;
  const temporary = join(path, staging);
  const destination = join(path, name);
  const fd = openSync(temporary, "wx", 0o600);
  try {
    try {
      writeFileSync(fd, JSON.stringify(value));
      fsyncSync(fd);
    } finally {
      closeSync(fd);
    }
    if (exclusive) linkSync(temporary, destination);
    else renameSync(temporary, destination);
  } finally {
    if (existsSync(temporary)) unlinkSync(temporary);
  }
  syncDirectory(path);
}

export function registeredSimulator(home = userInfo().homedir) {
  const path = directory(home, false);
  const registration = path && privateJson(join(path, "registered.json"), true);
  if (registration === null) return null;
  if (
    !exact(registration, ["version", "simulatorId"]) ||
    registration.version !== 1 ||
    typeof registration.simulatorId !== "string" ||
    !UUID.test(registration.simulatorId)
  )
    reject("The iOS simulator registration is invalid.");
  return registration.simulatorId.toUpperCase();
}

export function registerSimulator(simulatorId, home = userInfo().homedir) {
  if (!UUID.test(simulatorId)) reject("An iOS simulator UUID is required.");
  const path = directory(home, true);
  try {
    savePrivateJson(path, "registered.json", { version: 1, simulatorId }, true);
  } catch (error) {
    if (error.code !== "EEXIST") throw error;
    if (registeredSimulator(home) !== simulatorId)
      reject(
        "A different iOS simulator is already registered for this account.",
      );
  }
}

function validArtifact(value) {
  return (
    exact(value, ["executable", "sha256"]) &&
    typeof value.executable === "string" &&
    EXECUTABLE.test(value.executable) &&
    typeof value.sha256 === "string" &&
    SHA256.test(value.sha256)
  );
}

function validateJournal(value, simulatorId) {
  if (
    !exact(value, JOURNAL_FIELDS) ||
    value.version !== 1 ||
    value.bundleId !== BUNDLE ||
    value.simulatorId !== simulatorId ||
    typeof value.runId !== "string" ||
    !UUID.test(value.runId) ||
    typeof value.supervisor !== "string" ||
    !SHA256.test(value.supervisor) ||
    !validArtifact(value.artifact) ||
    !["installing", "running", "keys-cleared"].includes(value.phase) ||
    (value.phase === "installing"
      ? value.containers !== null
      : !exact(value.containers, ["data", "bundle"]) ||
        Object.values(value.containers).some(
          (id) => typeof id !== "string" || !UUID.test(id),
        ))
  )
    reject("The iOS simulator run journal is invalid.");
  return value;
}

export function simulatorJournal(simulatorId, home = userInfo().homedir) {
  if (registeredSimulator(home) !== simulatorId)
    reject("The iOS simulator has not been registered for managed reuse.");
  const path = directory(home, true);
  const name = `${simulatorId}.json`;
  return {
    read() {
      const value = privateJson(join(path, name));
      return value === null ? null : validateJournal(value, simulatorId);
    },
    write(value) {
      savePrivateJson(path, name, validateJournal(value, simulatorId));
    },
    clear() {
      unlinkSync(join(path, name));
      syncDirectory(path);
    },
  };
}

export function identifyContainers(inventory) {
  const data = inventory.data.length === 1 && basename(inventory.data[0]);
  const bundle = inventory.bundle.length === 1 && basename(inventory.bundle[0]);
  if (!data || !bundle || !UUID.test(data) || !UUID.test(bundle))
    reject(
      "The smoke installation does not have one verifiable app and data container.",
    );
  return { data, bundle };
}

function empty(inventory) {
  return !inventory.data.length && !inventory.bundle.length;
}

export function requireEmptySimulator(inventory) {
  if (!empty(inventory))
    reject(
      "The selected simulator already contains an unowned smoke app or data container. No state was changed.",
    );
}

function executableDigest(path) {
  const fd = openSync(
    path,
    constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK,
  );
  try {
    const info = fstatSync(fd);
    if (!info.isFile() || info.nlink !== 1 || info.size > 2 ** 31)
      reject("The smoke app executable is unsafe.");
    const file = createHash("sha256");
    const buffer = Buffer.alloc(1024 * 1024);
    let remaining = info.size;
    while (remaining > 0) {
      const count = readSync(fd, buffer, 0, Math.min(remaining, buffer.length));
      if (!count) reject("The smoke app executable changed while reading it.");
      remaining -= count;
      file.update(buffer.subarray(0, count));
    }
    if (readSync(fd, buffer, 0, 1))
      reject("The smoke app executable changed while reading it.");
    return file.digest("hex");
  } finally {
    closeSync(fd);
  }
}

export function fingerprintApp(path, executable) {
  if (!EXECUTABLE.test(executable) || !lstatSync(path).isDirectory())
    reject("The smoke app executable identity is invalid.");
  const main = executableDigest(join(path, executable));
  const debugPath = join(path, `${executable}.debug.dylib`);
  let debug = "";
  try {
    debug = executableDigest(debugPath);
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
  }
  return {
    executable,
    sha256: createHash("sha256")
      .update(main + debug)
      .digest("hex"),
  };
}

export function verifyInstalledApp(bundle, artifact) {
  const apps = readdirSync(bundle).filter((file) => file.endsWith(".app"));
  if (
    apps.length !== 1 ||
    fingerprintApp(join(bundle, apps[0]), artifact.executable).sha256 !==
      artifact.sha256
  )
    reject("The installed smoke app does not match the recorded executable.");
}

export async function recoverSimulator({
  journal,
  inspect,
  clearKeys,
  uninstall,
  verifyApp = verifyInstalledApp,
}) {
  const previous = journal.read();
  const inventory = await inspect();
  if (!previous) {
    requireEmptySimulator(inventory);
    return;
  }
  if (empty(inventory) && previous.phase !== "running") {
    journal.clear();
    return;
  }
  const containers = identifyContainers(inventory);
  const owned = previous.containers;
  if (
    owned &&
    (containers.data !== owned.data || containers.bundle !== owned.bundle)
  )
    reject("The smoke containers do not match the recorded run.");
  const [container] = inventory.data;
  const [bundle] = inventory.bundle;
  verifyApp(bundle, previous.artifact);
  const owner = privateJson(
    join(container, ".native-ios-smoke-owner"),
    previous.phase !== "running",
  );
  // The runner cannot launch before committing the running phase to disk.
  if (
    (previous.phase === "running" || owner !== null) &&
    (!exact(owner, ["version", "runId"]) ||
      owner.version !== 1 ||
      owner.runId !== previous.runId)
  )
    reject("Smoke container ownership changed.");
  if (previous.phase === "running") await clearKeys(previous, container);
  journal.write({ ...previous, containers, phase: "keys-cleared" });
  const retained = identifyContainers(await inspect());
  if (
    retained.data !== containers.data ||
    retained.bundle !== containers.bundle
  )
    reject("The smoke containers changed before uninstall.");
  await uninstall();
  requireEmptySimulator(await inspect());
  journal.clear();
}
