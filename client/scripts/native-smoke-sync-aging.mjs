import { hash } from "node:crypto";
import { mkdir, statfs, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { crc32, deflateSync } from "node:zlib";

export const scaleRounds = "ABCDEFGHIJKLMNOPQRST";

const limits = {
  inputFrame: 50,
  list: 100,
  open: 200,
  create: 100,
  capture: 200,
  peerRead: 5000,
  reopen: 2000,
};

export function scaleFields() {
  const fields = {};
  let previous = "ownerReceived";
  for (const key of scaleRounds) {
    fields["editReady" + key] = ["receiver", /^1$/u, previous];
    fields["editSeen" + key] = ["publisher", /^1$/u, "editReady" + key];
    fields["sent" + key] = [
      "receiver",
      /^\d{16}(:\d{1,10}){5}$/u,
      "editSeen" + key,
    ];
    previous = "seen" + key;
    fields[previous] = ["publisher", /^\d{1,10}$/u, "sent" + key];
  }
  for (const key of scaleRounds) {
    fields["open" + key] = ["receiver", /^1$/u, previous];
    fields["ready" + key] = ["receiver", /^\d{16}$/u, "open" + key];
    previous = "warm" + key;
    fields[previous] = ["receiver", /^\d{1,10}$/u, "ready" + key];
  }
  return fields;
}

export function scaleResults(messages) {
  const names = Object.keys(limits);
  const samples = Object.fromEntries(names.map((name) => [name, []]));
  for (const key of scaleRounds) {
    const row =
      messages
        .get("sent" + key)
        ?.split(":")
        .slice(1) ?? [];
    row.push(messages.get("seen" + key), messages.get("warm" + key));
    if (row.length !== names.length)
      throw new Error("Missing load round " + key);
    names.forEach((name, i) => {
      const us = Number(row[i]);
      if (!Number.isSafeInteger(us) || us <= 0)
        throw new Error("Invalid load sample: " + name + key);
      samples[name].push(us / 1000);
    });
  }
  return Object.fromEntries(
    names.map((name) => {
      const sorted = samples[name].sort((a, b) => a - b);
      const count = sorted.length;
      const p95 = sorted[Math.ceil(count * 0.95) - 1];
      return [
        name,
        {
          count,
          p95,
          max: sorted.at(-1),
          limit: limits[name],
          pass: p95 < limits[name],
        },
      ];
    }),
  );
}

export const fiveYearEdits = 5 * 365 * 100;
const editsPerPack = 7300;
// Git format 0 requires 20-byte SHA-1 IDs and pack checksums for this synthetic history.
const gitDigest = (bytes) => hash("sha1", bytes, "buffer");
const write = (path, data) =>
  writeFile(path, data, { mode: 0o600, flag: "wx" });

// The macOS guest has Node but need not have command-line developer tools.
// Store ordinary Git objects without deltas and index one bounded pack at a time.
function pack() {
  const header = Buffer.from("PACK00000000");
  header.writeUInt32BE(2, 4);
  const buffers = [header];
  const entries = [];
  let offset = header.length;
  function add(type, content) {
    const bytes = Buffer.from(content);
    const id = gitDigest(
      Buffer.concat([Buffer.from(`${type} ${bytes.length}\0`), bytes]),
    );
    const code = { commit: 1, tree: 2, blob: 3 }[type];
    // All fixture objects fit in two size octets (4 + 7 bits).
    if (!code || bytes.length >= 2048)
      throw new Error("Invalid fixture object");
    const first = (code << 4) | (bytes.length & 15);
    const prefix =
      bytes.length < 16 ? [first] : [first | 128, bytes.length >> 4];
    const record = Buffer.concat([
      Buffer.from(prefix),
      deflateSync(bytes, { level: 1, memLevel: 1, chunkSize: 512 }),
    ]);
    buffers.push(record);
    entries.push({ id, offset, crc: crc32(record) });
    offset += record.length;
    return id;
  }
  async function flush(directory) {
    const count = entries.length;
    header.writeUInt32BE(count, 8);
    const body = Buffer.concat(buffers);
    const checksum = gitDigest(body);
    const name = join(directory, `pack-${checksum.toString("hex")}`);
    await write(`${name}.pack`, Buffer.concat([body, checksum]));
    entries.sort((a, b) => a.id.compare(b.id));
    const table = Buffer.alloc(8 + 1024 + 28 * count);
    table.writeUInt32BE(0xff744f63, 0);
    table.writeUInt32BE(2, 4);
    let end = 0;
    for (let byte = 0; byte < 256; byte++) {
      while (end < count && entries[end].id[0] === byte) end++;
      table.writeUInt32BE(end, 8 + byte * 4);
    }
    entries.forEach(({ id, crc, offset }, i) => {
      id.copy(table, 1032 + 20 * i);
      table.writeUInt32BE(crc, 1032 + 20 * count + 4 * i);
      table.writeUInt32BE(offset, 1032 + 24 * count + 4 * i);
    });
    const index = Buffer.concat([table, checksum]);
    await write(`${name}.idx`, Buffer.concat([index, gitDigest(index)]));
  }
  return { add, flush };
}

export async function seedScale(profile, name, signal, disk = statfs) {
  if (!["calibration", "extreme"].includes(name))
    throw new Error("Invalid load profile");
  const full = name === "extreme";
  const { bavail, bsize } = await disk(profile);
  const required = full ? 256 : 2;
  if (!(bavail * bsize >= required * 1024 ** 3))
    throw new Error(`Load fixture requires ${required} GiB free in the guest`);
  const edits = full ? 499999 : 399;
  return { edits, ...(await buildHistory(profile, edits, signal, true)) };
}

export async function seedHistory(profile, edits, signal) {
  if (!Number.isInteger(edits) || edits < 0 || edits > fiveYearEdits)
    throw new Error("Invalid edit count");
  return buildHistory(profile, edits, signal, false);
}

async function buildHistory(profile, edits, signal, scale) {
  const repo = join(profile, "aging.git");
  await mkdir(repo, { mode: 0o700 });
  const packs = join(repo, "objects", "pack");
  await mkdir(packs, { recursive: true, mode: 0o700 });
  await mkdir(join(repo, "refs", "heads"), { recursive: true, mode: 0o700 });
  let parent, previous, empty, sample;
  for (let start = 0; start <= edits; start += editsPerPack) {
    signal?.throwIfAborted();
    const { add, flush } = pack();
    empty ??= add("tree", "");
    for (let i = start; i <= edits && i < start + editsPerPack; i++) {
      const blob = add(
        "blob",
        i === edits ? "# Garden\n" : `Garden log ${i}\n`,
      );
      const tree = add(
        "tree",
        Buffer.concat([
          Buffer.from("40000 .situate\0"),
          empty,
          Buffer.from("100644 Daily.md\0"),
          blob,
        ]),
      ).toString("hex");
      const record = JSON.stringify({
        version: 1,
        parent_tree: previous ?? null,
        result_tree: tree,
        fact: { kind: parent ? "observation" : "change" },
      });
      const at =
        1609459200 +
        (scale ? Math.floor((i * 5 * 365 * 86400) / edits) : i * 864);
      const signature = `Situate <content@situate.invalid> ${at} +0000`;
      const summary = parent ? "externalChanges" : "initialContent";
      parent = add(
        "commit",
        `tree ${tree}\n${parent ? `parent ${parent}\n` : ""}` +
          `author ${signature}\ncommitter ${signature}\n\n` +
          `native.history.${summary}\n\nSituate-History: ${record}`,
      ).toString("hex");
      if (i === Math.floor(edits / 2)) sample = parent;
      previous = tree;
    }
    await flush(packs);
  }
  await write(
    join(repo, "config"),
    "[core]\n\trepositoryformatversion = 0\n\tbare = true\n",
  );
  await write(join(repo, "refs", "heads", "main"), `${parent}\n`);
  await write(join(repo, "HEAD"), "ref: refs/heads/main\n");
  return { repo, sample };
}
