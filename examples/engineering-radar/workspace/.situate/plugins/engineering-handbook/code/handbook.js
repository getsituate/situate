const paths = new Map([
  ["ADR-017", "Handbook/ADR-017 - Sign-in migration.md"],
  ["API-004", "Handbook/Payment API contract.md"],
  ["REL-002", "Handbook/Release checklist.md"],
]);

export const scope = {
  id: "engineering-handbook-v1",
  included: [...paths.values()],
  excluded: ["All other workspace files"],
  constraints: ["Each file must retain its document ID in the first heading."],
};

export async function readHandbook(host, id) {
  if (id !== undefined && !paths.has(id)) return [];
  const entries = await host.files.list({
    roots: ["Handbook"],
    extensions: [".md"],
  });
  host.signal.throwIfAborted();
  const visible = new Set(entries.map((entry) => entry.path));
  const selected = [...paths].filter(
    ([key, path]) => (id === undefined || key === id) && visible.has(path),
  );
  if (!selected.length) return [];
  const files = await host.files.readMany(selected.map(([, path]) => path));
  host.signal.throwIfAborted();
  return files.flatMap(({ path, text, revision }, index) => {
    const [key, expectedPath] = selected[index];
    const title = /^# ([^\r\n]+)/.exec(text)?.[1].trim();
    if (
      path !== expectedPath ||
      !title?.startsWith(`${key}: `) ||
      title.length > 2048 ||
      typeof revision !== "string" ||
      !revision.trim() ||
      revision.length > 1024
    )
      return [];
    return [{ id: key, path, title, text, revision }];
  });
}

export function sections(text) {
  const fields = new Map();
  for (const section of text.split(/^## /m).slice(1)) {
    const [label, ...lines] = section.split(/\r?\n/);
    const value = lines.join("\n").replaceAll("`", "").trim();
    if (
      !/^[A-Za-z][A-Za-z -]{0,63}$/.test(label) ||
      !value ||
      value.length > 2048
    )
      continue;
    const id = label.toLowerCase().replaceAll(" ", "-");
    fields.set(id, { id, label, value });
    if (fields.size === 32) break;
  }
  return [...fields.values()];
}

const windowsDevice =
  /^(?:con|prn|aux|nul|conin\$|conout\$|(?:com|lpt)[1-9¹²³])$/i;

function validWindowsPath(path) {
  return (
    typeof path === "string" &&
    /^[a-z]:\\/i.test(path) &&
    ![...path].some((char) => char.charCodeAt(0) < 32) &&
    path
      .slice(3)
      .split("\\")
      .every(
        (part) =>
          part &&
          !/[<>:"/|?*\uFFFD]|[. ]$/.test(part) &&
          !windowsDevice.test(part.split(".", 1)[0].trimEnd()),
      )
  );
}

function rootCommand(shell) {
  if (shell.available !== true) return null;
  if (shell.platform === "macos")
    return { executable: "/bin/pwd", args: ["-P"] };
  const { interpreter, interpreterDialect, interpreterArgs } = shell;
  if (
    shell.platform !== "windows" ||
    interpreterDialect !== "windowsPowerShell" ||
    !validWindowsPath(interpreter) ||
    !interpreter.toLowerCase().endsWith("\\powershell.exe") ||
    !Array.isArray(interpreterArgs) ||
    !interpreterArgs.includes("-NoProfile") ||
    interpreterArgs.at(-1) !== "-Command" ||
    !interpreterArgs
      .slice(0, -1)
      .every((arg) =>
        ["-NoLogo", "-NoProfile", "-NonInteractive"].includes(arg),
      )
  )
    return null;
  return {
    executable: interpreter,
    args: [
      ...interpreterArgs,
      "$ErrorActionPreference = 'Stop'; " +
        "[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false, $true); " +
        "[Console]::Out.WriteLine([Environment]::CurrentDirectory)",
    ],
  };
}

function utf8Size(text) {
  return new globalThis.TextEncoder().encode(text).byteLength;
}

function complete(stream) {
  return (
    stream?.truncated === false &&
    stream.incomplete === false &&
    typeof stream.text === "string" &&
    stream.totalBytes === stream.capturedBytes &&
    stream.capturedBytes === utf8Size(stream.text)
  );
}

async function workspaceRoot(host) {
  const shell = await host.process.capability();
  host.signal.throwIfAborted();
  const request = rootCommand(shell);
  if (!request) return { error: "unsupported" };
  const reply = await host.process.run(request);
  host.signal.throwIfAborted();
  const command = reply.commandResult?.Ok;
  if (command?.outcome === "cancelled") return { error: "cancelled" };
  if (
    reply.isError !== false ||
    reply.reconciliationError !== null ||
    command?.outcome !== "exited" ||
    command.exitCode !== 0 ||
    command.signal !== null ||
    !complete(command.stdout) ||
    !complete(command.stderr) ||
    command.stderr.text
  )
    return { error: "unavailable" };
  const windows = shell.platform === "windows";
  const ending = windows ? "\r\n" : "\n";
  const { text } = command.stdout;
  if (!text.endsWith(ending)) return { error: "unavailable" };
  const root = text.slice(0, -ending.length);
  if (windows)
    return validWindowsPath(root)
      ? { root, separator: "\\" }
      : { error: "unavailable" };
  if (
    !root.startsWith("/") ||
    /[\r\n\uFFFD]/.test(root) ||
    root.includes("\0") ||
    root
      .slice(1)
      .split("/")
      .some((part) => !part || part === "." || part === "..")
  )
    return { error: "unavailable" };
  return { root, separator: "/" };
}

export async function readOriginal(host, file) {
  const relative = paths.get(file.id);
  if (!relative || relative !== file.path) return { error: "not-found" };
  const { root, separator, error } = await workspaceRoot(host);
  host.signal.throwIfAborted();
  if (error) return { error };
  // The host opens the absolute path separately from the versioned file read.
  const current = async () => {
    const [entry] = await host.files.readMany([relative]);
    host.signal.throwIfAborted();
    return entry?.path === relative && entry.revision === file.revision;
  };
  if (!(await current())) return { error: "not-found" };
  const path = [root, ...relative.split("/")].join(separator);
  const reply = await host.documents.fromFile(path);
  host.signal.throwIfAborted();
  if (reply.error || !reply.original) {
    const codes = [
      "unsupported",
      "permission",
      "not-found",
      "cancelled",
      "too-large",
    ];
    return { error: codes.includes(reply.error) ? reply.error : "unavailable" };
  }
  if (!(await current())) return { error: "not-found" };
  if (reply.original.size !== utf8Size(file.text))
    return { error: "unavailable" };
  return { original: reply.original };
}
