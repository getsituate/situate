import { blocks, decodeBytes, encodeBytes, type ByteSource } from "./bytes";
import { serviceError } from "./errors";
import type { ProtocolCall } from "./transport";
import type {
  ImapArgument,
  ImapChange,
  ImapFetchItem,
  ImapMessages,
  ImapResponse,
  ImapResult,
  ImapSelectOptions,
  ImapSession,
  ImapTarget,
} from "./imap";

type Extended = Omit<
  ImapSession,
  "listMailboxes" | "search" | "fetchMetadata" | "fetchRaw" | "close"
>;
type Options = {
  write?: boolean;
  select?: string;
  target?: ImapTarget;
  invalidate?: boolean;
  idleMs?: number;
};
type Exchange = (
  name: string,
  args?: readonly ImapArgument[],
  options?: Options,
) => AsyncIterable<ImapResponse>;

function invalid(): never {
  throw serviceError("ipc_invalid_arguments");
}

function number(value: number, min = 1) {
  if (!Number.isSafeInteger(value) || value < min || value > 4294967295)
    invalid();
  return String(value);
}

function modSeq(value: string) {
  if (!/^\d{1,20}$/.test(value)) invalid();
  return atom(value);
}

function atom(value: string) {
  if (
    typeof value !== "string" ||
    !/^[!-~]+$/.test(value) ||
    /[(){}"]/.test(value)
  )
    invalid();
  return { atom: value };
}

function atoms(values: readonly string[]) {
  return values.map(atom);
}

function uids(messages: ImapMessages) {
  const values = "uid" in messages ? [messages.uid] : messages.uids;
  return atom(values.map((value) => number(value)).join(","));
}

function mode(change: ImapChange, field: string) {
  if (change === "add") return atom(`+${field}`);
  if (change === "remove") return atom(`-${field}`);
  if (change === "replace") return atom(field);
  return invalid();
}

function item(value: ImapFetchItem) {
  if (typeof value === "string") {
    if (
      !/^(?:UID|BODY|BODYSTRUCTURE|FLAGS|ENVELOPE|INTERNALDATE|RFC822\.SIZE|MODSEQ|X-GM-(?:MSGID|THRID|LABELS))$/i.test(
        value,
      )
    )
      invalid();
    return atom(value);
  }
  if ("binarySize" in value) return atom(`BINARY.SIZE[${value.binarySize}]`);
  const { section, markSeen, binary, offset, count } = value;
  if (
    !/^(?:\d+\.)*(?:\d+|HEADER|TEXT|MIME|HEADER\.FIELDS(?:\.NOT)? \([A-Za-z0-9-]+(?: [A-Za-z0-9-]+)*\))?$/i.test(
      section,
    )
  )
    invalid();
  const partial =
    count === undefined && offset === undefined
      ? ""
      : `<${number(offset ?? 0, 0)}.${number(count ?? 0)}>`;
  return {
    atom: `${binary ? "BINARY" : "BODY"}${markSeen ? "" : ".PEEK"}[${section}]${partial}`,
  };
}

// A line ends at each synchronizing literal. The native session supplies its byte count.
function encode(name: string, args: readonly ImapArgument[]) {
  if (!/^[a-zA-Z0-9][a-zA-Z0-9._-]*$/.test(name)) invalid();
  const lines: string[] = [];
  const sources: ByteSource[] = [];
  let line = name;
  function append(arg: ImapArgument, depth: number) {
    if (depth > 32) invalid();
    if (typeof arg === "string") {
      if (/\p{Cc}/u.test(arg)) invalid();
      line += `"${arg.replace(/["\\]/g, "\\$&")}"`;
    } else if ("atom" in arg) {
      if (
        !/^(?:BODY|BINARY)(?:\.PEEK)?\[(?:\d+\.)*HEADER\.FIELDS(?:\.NOT)? \([A-Za-z0-9-]+(?: [A-Za-z0-9-]+)*\)\](?:<\d+\.\d+>)?$/i.test(
          arg.atom,
        )
      )
        atom(arg.atom);
      line += arg.atom;
    } else if ("literal" in arg) {
      sources.push(arg.literal);
      lines.push(line + (arg.binary ? "~" : ""));
      line = "";
    } else {
      line += "(";
      arg.forEach((value, index) => {
        if (index) line += " ";
        append(value, depth + 1);
      });
      line += ")";
    }
  }
  for (const arg of args) {
    line += " ";
    append(arg, 0);
  }
  lines.push(line);
  return { lines, sources };
}

interface Page {
  id: string | null;
  value: Exclude<ImapResponse, { data: Uint8Array }> | { data: string };
}

export function operations(call: ProtocolCall, id: string) {
  async function* stream(
    name: string,
    args: readonly ImapArgument[] = [],
    options: Options = {},
  ): AsyncIterable<ImapResponse> {
    const { target, ...rest } = options;
    if ("target" in options) {
      if (!target || typeof target.mailbox !== "string" || !target.mailbox)
        invalid();
      number(target.uidValidity);
    }
    const identity = target && {
      mailbox: target.mailbox,
      uidValidity: target.uidValidity,
    };
    const { lines, sources } = encode(name, args);
    for (const [index, source] of sources.entries()) {
      let empty = true;
      for await (const chunk of blocks(source)) {
        await call("stage", {
          id,
          index,
          start: empty,
          data: encodeBytes(chunk),
        });
        empty = false;
      }
      if (empty) await call("stage", { id, index, start: true, data: "" });
    }
    const command = {
      lines,
      write: false,
      ...rest,
      ...(identity && { target: identity }),
    };
    let page = await call<Page>("command", { id, command });
    while (true) {
      const { value } = page;
      if ("data" in value)
        yield {
          data: decodeBytes(
            value.data,
            512 * 1024,
            "native.plugins.imapFailed",
          ),
        };
      else yield page.id === null ? { ...value, tagged: true } : value;
      if (page.id === null) return;
      page = await call<Page>("next", { id: page.id });
    }
  }
  return {
    stream,
    methods: (exchange: Exchange, closed: () => void) =>
      methods(exchange, async () => {
        await call("close", { id });
        closed();
      }),
  };
}

function methods(exchange: Exchange, close: () => Promise<void>): Extended {
  async function run(
    name: string,
    args: readonly ImapArgument[] = [],
    options: Options = {},
  ): Promise<ImapResult> {
    const lines: string[] = [];
    let length = 0;
    const decoder = new TextDecoder();
    for await (const response of exchange(name, args, options)) {
      if ("line" in response && response.tagged)
        return { lines, completion: response.line };
      const text =
        "line" in response
          ? decoder.decode() + response.line
          : decoder.decode(response.data, { stream: true });
      length += text.length;
      if (length > 2 * 1024 * 1024 || lines.length >= 2048) {
        if (options.write)
          throw serviceError("native.plugins.imapUncertain", "unknown");
        throw serviceError("native.plugins.networkLimit");
      }
      lines.push(text);
    }
    throw serviceError("native.plugins.imapFailed");
  }
  async function tokens(name: string, key: string, args: ImapArgument[]) {
    const { lines } = await run(name, args);
    return lines.flatMap((line) => {
      const [tag, kind, ...values] = line.split(" ");
      return tag === "*" && kind?.toUpperCase() === key ? values : [];
    });
  }
  async function select(
    mailbox: string,
    readOnly: boolean,
    options?: ImapSelectOptions,
  ) {
    const args: ImapArgument[] = [mailbox];
    const q = options?.qresync;
    if (q) {
      const values = [atom(number(q.uidValidity)), modSeq(q.modSeq)];
      if (q.knownUids !== undefined) values.push(atom(q.knownUids));
      args.push([atom("QRESYNC"), values]);
    } else if (options?.condstore) args.push([atom("CONDSTORE")]);
    const result = await run(readOnly ? "EXAMINE" : "SELECT", args, {
      select: mailbox,
    });
    const all = [...result.lines, result.completion].join("\n");
    const uidValidity = Number(
      /^(?:\*|X) OK \[UIDVALIDITY (\d+)\]/im.exec(all)?.[1],
    );
    const exists = Number(/^\* (\d+) EXISTS$/im.exec(all)?.[1]);
    const highestModSeq = /^\* OK \[HIGHESTMODSEQ (\d+)\]/im.exec(all)?.[1];
    if (!uidValidity || !Number.isSafeInteger(exists))
      throw serviceError("native.plugins.imapFailed");
    return {
      ...result,
      mailbox,
      uidValidity,
      exists,
      readOnly: readOnly || /\[READ-ONLY\]/i.test(result.completion),
      ...(highestModSeq && { highestModSeq }),
    };
  }
  async function transfer(
    operation: "COPY" | "MOVE",
    target: ImapMessages,
    to: string,
  ) {
    const result = await run(
      "UID",
      [atom(operation), uids(target), to],
      modify(target),
    );
    for (const line of [...result.lines, result.completion]) {
      const match = /^(?:\*|X) OK \[COPYUID (\d+) ([\d,:]+) ([\d,:]+)\]/i.exec(
        line,
      );
      if (match)
        return {
          ...result,
          copyUid: {
            uidValidity: Number(match[1]),
            source: match[2]!,
            destination: match[3]!,
          },
        };
    }
    return result;
  }
  const write = { write: true };
  const invalidate = { write: true, invalidate: true };
  const modify = (target: ImapTarget) => ({ write: true, target });
  return {
    capabilities: () => tokens("CAPABILITY", "CAPABILITY", []),
    enable: (values) => tokens("ENABLE", "ENABLED", atoms(values)),
    noop: () => run("NOOP"),
    async logout() {
      await run("LOGOUT");
      await close();
    },
    list(options = {}) {
      const args: ImapArgument[] = [];
      if (options.select?.length) args.push(atoms(options.select));
      const patterns = options.patterns ?? ["*"];
      args.push(
        options.reference ?? "",
        patterns.length === 1 ? patterns[0]! : patterns,
      );
      const returns: ImapArgument[] = atoms(options.return ?? []);
      if (options.status) returns.push(atom("STATUS"), atoms(options.status));
      if (returns.length) args.push(atom("RETURN"), returns);
      return exchange("LIST", args);
    },
    namespace: () => run("NAMESPACE"),
    status: (name, keys) => run("STATUS", [name, atoms(keys)]),
    subscribe: (name) => run("SUBSCRIBE", [name], write),
    unsubscribe: (name) => run("UNSUBSCRIBE", [name], write),
    createMailbox: (name, use) =>
      run("CREATE", use ? [name, [atom("USE"), atoms(use)]] : [name], write),
    renameMailbox: (name, to) => run("RENAME", [name, to], invalidate),
    deleteMailbox: (name) => run("DELETE", [name], invalidate),
    select: (name, options) => select(name, false, options),
    examine: (name, options) => select(name, true, options),
    unselect: () => run("UNSELECT", [], { invalidate: true }),
    closeMailbox: (target) => run("CLOSE", [], { ...invalidate, target }),
    expunge: (target) => run("EXPUNGE", [], modify(target)),
    uidExpunge: (target) =>
      run("UID", [atom("EXPUNGE"), uids(target)], modify(target)),
    storeFlags(target, change, flags, since) {
      const args: ImapArgument[] = [atom("STORE"), uids(target)];
      if (since !== undefined)
        args.push([atom("UNCHANGEDSINCE"), modSeq(since)]);
      return run(
        "UID",
        [...args, mode(change, "FLAGS"), atoms(flags)],
        modify(target),
      );
    },
    copy: (target, to) => transfer("COPY", target, to),
    move: (target, to) => transfer("MOVE", target, to),
    async append(mailbox, literal, options) {
      const args: ImapArgument[] = [mailbox];
      if (options?.flags) args.push(atoms(options.flags));
      if (options?.internalDate) args.push(options.internalDate);
      args.push({ literal, binary: options?.binary ?? false });
      const result = await run("APPEND", args, write);
      const match = /^X OK \[APPENDUID (\d+) (\d+)\]/i.exec(result.completion);
      return match
        ? {
            ...result,
            message: {
              mailbox,
              uidValidity: Number(match[1]),
              uid: Number(match[2]),
            },
          }
        : result;
    },
    uidSearch(target, criteria, returns) {
      const args: ImapArgument[] = [atom("SEARCH")];
      if (returns) args.push(atom("RETURN"), atoms(returns));
      return exchange("UID", [...args, ...criteria], { target });
    },
    fetch(target, items, options) {
      const args: ImapArgument[] = [
        atom("FETCH"),
        uids(target),
        items.map(item),
      ];
      if (options?.changedSince !== undefined) {
        const modifiers = [atom("CHANGEDSINCE"), modSeq(options.changedSince)];
        if (options.vanished) modifiers.push(atom("VANISHED"));
        args.push(modifiers);
      } else if (options?.vanished) invalid();
      return exchange("UID", args, {
        target,
        write: items.some(
          (v) => typeof v === "object" && "markSeen" in v && !!v.markSeen,
        ),
      });
    },
    idle(timeoutMs) {
      if (
        !Number.isInteger(timeoutMs) ||
        timeoutMs < 1 ||
        timeoutMs > 1_740_000
      )
        invalid();
      return run("IDLE", [], { idleMs: timeoutMs });
    },
    sort: (target, keys, criteria, charset = "UTF-8") =>
      exchange("UID", [atom("SORT"), atoms(keys), atom(charset), ...criteria], {
        target,
      }),
    thread: (target, algorithm, criteria, charset = "UTF-8") =>
      exchange(
        "UID",
        [atom("THREAD"), atom(algorithm), atom(charset), ...criteria],
        { target },
      ),
    getQuota: (root) => run("GETQUOTA", [root]),
    getQuotaRoot: (name) => run("GETQUOTAROOT", [name]),
    setQuota: (root, limits) =>
      run(
        "SETQUOTA",
        [
          root,
          Object.entries(limits).flatMap(([key, value]) => [
            atom(key),
            atom(number(value, 0)),
          ]),
        ],
        write,
      ),
    getAcl: (name) => run("GETACL", [name]),
    setAcl: (name, who, rights) => run("SETACL", [name, who, rights], write),
    deleteAcl: (name, who) => run("DELETEACL", [name, who], write),
    listRights: (name, who) => run("LISTRIGHTS", [name, who]),
    myRights: (name) => run("MYRIGHTS", [name]),
    getMetadata: (name, entries, depth) =>
      exchange(
        "GETMETADATA",
        depth === undefined
          ? [name, entries]
          : [[atom("DEPTH"), atom(String(depth))], name, entries],
      ),
    setMetadata: (name, entries) =>
      run(
        "SETMETADATA",
        [
          name,
          Object.entries(entries).flatMap(([key, value]) => [
            key,
            value === null
              ? atom("NIL")
              : typeof value === "string"
                ? value
                : { literal: value },
          ]),
        ],
        write,
      ),
    gmailSearch: (target, query) =>
      exchange("UID", [atom("SEARCH"), atom("X-GM-RAW"), query], { target }),
    storeLabels: (target, change, labels) =>
      run(
        "UID",
        [atom("STORE"), uids(target), mode(change, "X-GM-LABELS"), labels],
        modify(target),
      ),
    command: (name, args) => exchange(name, args, invalidate),
  };
}
