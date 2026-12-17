import { execFileSync, spawnSync } from "node:child_process";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  realpathSync,
  rmdirSync,
} from "node:fs";
import { dirname, isAbsolute, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { registeredSimulator, savePrivateJson } from "./native-ios-lease.mjs";
import { developmentIdentifier, sessionPaths } from "./ios-xcode.mjs";
import {
  inspectContainers,
  regularBytes,
  simulatorContainers,
  validateSimulator,
} from "./test-native-ios.mjs";

function inventory() {
  const cli = [
    "/opt/homebrew/bin/xcodebuildmcp",
    "/usr/local/bin/xcodebuildmcp",
  ].find(existsSync);
  if (!cli)
    throw new Error(
      "Install xcodebuildmcp with Homebrew to list iOS simulators.",
    );
  try {
    const result = JSON.parse(
      execFileSync(
        cli,
        ["simulator-management", "list", "--enabled", "--output", "json"],
        { encoding: "utf8", timeout: 15000, stdio: ["ignore", "pipe", "pipe"] },
      ),
    );
    if (result.didError === false && Array.isArray(result.data.simulators))
      return result.data.simulators;
  } catch {
    // The CLI can also fail before producing a JSON response.
  }
  throw new Error("Cannot list iOS simulators. Check Xcode and xcodebuildmcp.");
}

export async function fixtureTargets(
  paths,
  devices,
  reserved,
  containers = simulatorContainers,
) {
  const config = JSON.parse(
    readFileSync(join(paths.native, "tauri.conf.json"), "utf8"),
  );
  const bundle = developmentIdentifier(paths, config.identifier);
  const targets = [];
  for (const device of devices) {
    if (
      !device.isAvailable ||
      device.state !== "Booted" ||
      !/^iOS\b/.test(device.runtime)
    )
      continue;
    const id = validateSimulator(device.simulatorId);
    if (id === reserved) continue;
    const app = await inspectContainers(containers(id), undefined, bundle);
    if (!app.bundle.length || !app.data.length) continue;
    const documents = join(app.data[0], "Documents");
    if (
      !lstatSync(documents, { throwIfNoEntry: false })?.isDirectory() ||
      realpathSync(documents) !== documents
    )
      throw new Error(
        "Cannot verify the simulator's Documents folder. Open Situate in Xcode and try again.",
      );
    const name = device.name.replace(/\p{Cc}/gu, " ");
    targets.push({
      id,
      bundle,
      label: `${name} · ${device.runtime} · ${id.slice(0, 8)}`,
      documents,
    });
  }
  return targets;
}

async function main([action, id, ...args]) {
  const paths = sessionPaths(fileURLToPath(new URL("../", import.meta.url)));
  const getTargets = () =>
    fixtureTargets(paths, inventory(), registeredSimulator());
  if (action === "list") {
    const targets = await getTargets();
    console.log(
      JSON.stringify(targets.map(({ id, label }) => ({ id, label }))),
    );
    return;
  }
  if (action === "register" && args.length === 1)
    return createFixture(paths, getTargets, id, null, args[0]);
  if (action !== "create" || args.length !== 2 || !args[0] || !args[1])
    throw new Error("Choose a template and enter a workspace name.");
  return createFixture(paths, getTargets, id, args[0], args[1]);
}

const registryName = "workspaces-v1.json";

// The app keeps the registry in memory. A later save would undo an external edit.
function requireStopped(target, execute) {
  const result = execute(
    "/usr/bin/xcrun",
    ["simctl", "spawn", target.id, "launchctl", "list"],
    { encoding: "utf8", timeout: 10000 },
  );
  const lines = result.stdout?.trim().split(/\r?\n/) ?? [];
  if (
    result.status !== 0 ||
    lines.length < 2 ||
    !/^PID\s+Status\s+Label$/.test(lines.shift())
  )
    throw new Error(
      "Cannot verify whether Situate is running on the simulator.",
    );
  for (const line of lines) {
    const row = /^(-|\d+)\s+-?\d+\s+(\S.*)$/.exec(line.trim());
    if (!row) throw new Error("Cannot read the simulator process list.");
    const [, pid, label] = row;
    if (pid !== "-" && label.split("[")[0].split(":").at(-1) === target.bundle)
      throw new Error(
        "Stop Situate in Xcode first. Leave the simulator running.",
      );
  }
}

function registryDirectory({ documents, bundle }) {
  const library = join(dirname(documents), "Library");
  const support = join(library, "Application Support");
  const directory = join(support, bundle);
  if (
    !lstatSync(library).isDirectory() ||
    realpathSync(documents) !== documents
  )
    throw new Error("Invalid simulator app container.");
  for (const path of [support, directory]) {
    mkdirSync(path, { recursive: true, mode: 0o700 });
    if (!lstatSync(path).isDirectory())
      throw new Error("Invalid simulator application support directory.");
  }
  return directory;
}

function validLocations(list) {
  return (
    Array.isArray(list) &&
    list.every(
      (item) =>
        item?.id &&
        item.handle &&
        Object.keys(item).length === 5 &&
        ["id", "handle", "name", "kind", "display"].every(
          (key) => typeof item[key] === "string",
        ),
    ) &&
    new Set(list.map((item) => item.id)).size === list.length
  );
}

function loadRegistry(directory) {
  const path = join(directory, registryName);
  const info = lstatSync(path, { throwIfNoEntry: false });
  if (!info) return { version: 1, known: [], restore: [] };
  if (!info.isFile() || info.nlink !== 1)
    throw new Error("Unsafe simulator workspace list.");
  const source = new TextDecoder("utf-8", { fatal: true }).decode(
    regularBytes(path),
  );
  // JSON.parse silently drops earlier entries with the same key. Reject them
  // before replacing a registry that the app itself would refuse to open.
  const check = spawnSync(
    "/usr/bin/python3",
    [
      "-I",
      "-c",
      `
import json, sys
def unique(pairs):
    if len(dict(pairs)) != len(pairs):
        raise ValueError("Duplicate workspace field")
json.loads(sys.stdin.buffer.read(), object_pairs_hook=unique)
`,
    ],
    { input: source },
  );
  if (check.status !== 0)
    throw new Error("Cannot validate simulator workspace list.");
  const registry = JSON.parse(source);
  if (
    registry?.version !== 1 ||
    Object.keys(registry).length !== 3 ||
    !validLocations(registry.known) ||
    !validLocations(registry.restore)
  )
    throw new Error("Invalid or unsupported simulator workspace list.");
  return registry;
}

function registerWorkspace(target, name, execute) {
  const marker = join(target.documents, name, ".situate");
  if (!lstatSync(marker).isDirectory() || realpathSync(marker) !== marker)
    throw new Error("Invalid simulator workspace folder.");
  const identityPath = join(marker, "workspace.json");
  if (!lstatSync(identityPath).isFile())
    throw new Error("Invalid workspace identity.");
  const { version, id: identity } = JSON.parse(
    regularBytes(identityPath, 1024),
  );
  if (
    version !== 1 ||
    typeof identity !== "string" ||
    !/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(
      identity,
    )
  )
    throw new Error("Invalid workspace identity.");
  requireStopped(target, execute);
  const directory = registryDirectory(target);
  const lock = join(directory, ".fixture-registration");
  mkdirSync(lock, { mode: 0o700 });
  try {
    const registry = loadRegistry(directory);
    const id = `ios-documents:${name}`;
    if (registry.known.some((entry) => entry.id === id)) return;
    registry.known.push({
      id,
      name,
      handle: name,
      kind: "ios-documents",
      display: JSON.stringify({
        key: "native.provider.documents.path",
        params: { path: name },
      }),
    });
    savePrivateJson(directory, registryName, registry);
  } finally {
    rmdirSync(lock);
  }
}

function buildGenerator(root, execute) {
  const result = execute(
    "cargo",
    [
      "build",
      "--locked",
      "-p",
      "situate-fixtures",
      "--bin",
      "situate-fixtures",
      "--message-format=json-render-diagnostics",
    ],
    {
      cwd: root,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "inherit"],
      maxBuffer: 16 * 1024 * 1024,
    },
  );
  if (result.error) throw result.error;
  if (result.status !== 0)
    throw new Error("Could not build the fixture generator.");
  for (const line of result.stdout.trim().split(/\r?\n/)) {
    const message = JSON.parse(line);
    if (
      message.reason === "compiler-artifact" &&
      message.target.name === "situate-fixtures" &&
      message.target.kind.includes("bin") &&
      message.executable &&
      isAbsolute(message.executable)
    )
      return message.executable;
  }
  throw new Error("Cargo did not report the fixture generator executable.");
}

export async function createFixture(
  paths,
  getTargets,
  id,
  template,
  name,
  execute = spawnSync,
) {
  if (
    !name ||
    name.includes("/") ||
    name.includes("\\") ||
    name === "." ||
    name === ".."
  )
    throw new Error("Enter a workspace name, not a path.");
  // Xcode can move the app's data container while Cargo is compiling.
  const generator =
    template === null ? null : buildGenerator(paths.root, execute);
  const target = (await getTargets()).find((device) => device.id === id);
  if (!target)
    throw new Error(
      "Simulator unavailable. Run this checkout in Xcode and select the simulator again.",
    );
  if (generator) {
    requireStopped(target, execute);
    loadRegistry(registryDirectory(target));
    const result = execute(
      generator,
      ["create", template, target.documents, name],
      { cwd: paths.root, stdio: "inherit" },
    );
    if (result.error) throw result.error;
    if (result.status !== 0) {
      if (
        !lstatSync(target.documents, { throwIfNoEntry: false })?.isDirectory()
      )
        throw new Error(
          "The simulator app folder changed during creation. Stop Situate and wait for Xcode to finish installing before trying again.",
        );
      throw new Error("The fixture generator did not finish successfully.");
    }
  }
  try {
    registerWorkspace(target, name, execute);
  } catch (error) {
    if (template === null) throw error;
    throw new Error(
      `Created “${name}”, but could not add it to the workspace list: ${error.message}\nRetry with: node scripts/ios-fixture.mjs register ${id} '${name.replaceAll("'", "'\\''")}'`,
      { cause: error },
    );
  }
  console.log(
    `Start Situate on ${target.label} and select “${name}” in the workspace list.`,
  );
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
) {
  try {
    await main(process.argv.slice(2));
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
