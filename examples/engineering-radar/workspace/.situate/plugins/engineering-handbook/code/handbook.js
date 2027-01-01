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

async function workspaceRoot(host) {
  const capability = await host.process.capability();
  host.signal.throwIfAborted();
  if (!capability.available || capability.platform !== "macos") return null;
  const reply = await host.process.run({
    executable: "/bin/pwd",
    args: ["-P"],
  });
  host.signal.throwIfAborted();
  const command = reply.commandResult?.Ok;
  const output = command?.stdout;
  if (
    reply.isError ||
    command?.outcome !== "exited" ||
    command.exitCode !== 0 ||
    output.truncated ||
    output.incomplete ||
    !output.text.endsWith("\n")
  )
    throw new Error("Workspace folder unavailable");
  const root = output.text.slice(0, -1);
  if (
    !root.startsWith("/") ||
    /[\r\n\uFFFD]/.test(root) ||
    root.includes("\0") ||
    root
      .slice(1)
      .split("/")
      .some((part) => !part || part === "." || part === "..")
  )
    throw new Error("Invalid workspace folder");
  return root;
}

export async function readOriginal(host, file) {
  const root = await workspaceRoot(host);
  host.signal.throwIfAborted();
  if (!root) return { error: "unsupported" };
  // The host opens the absolute path separately from the versioned file read.
  const current = async () => {
    const [entry] = await host.files.readMany([file.path]);
    host.signal.throwIfAborted();
    return entry?.path === file.path && entry.revision === file.revision;
  };
  if (!(await current())) return { error: "not-found" };
  const reply = await host.documents.fromFile(`${root}/${file.path}`);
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
  return { original: reply.original };
}
