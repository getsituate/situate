import { serviceError } from "./errors";
import {
  managedStream,
  decodeBytes,
  type ByteStream,
  type ByteSource,
} from "./bytes";
import { operations } from "./imap-commands";
import { bindConnection } from "../connection-binding";
import { protocolCall, type ProtocolCall } from "./transport";

export interface ImapConnection {
  host: string;
  port: number;
  security: "tls" | "starttls";
  username: string;
  idleTimeoutMs?: number;
  credential: string;
  auth?: "password" | "xoauth2" | "oauth";
}

export interface ImapMailbox {
  name: string;
  attributes: string[];
}

export interface ImapQuery {
  mailbox: string;
  unseen?: boolean;
  subject?: string;
  from?: string;
  to?: string;
  cc?: string;
  bcc?: string;
  body?: string;
  text?: string;
  before?: string;
  since?: string;
  larger?: number;
  smaller?: number;
  flagged?: boolean;
  deleted?: boolean;
  answered?: boolean;
  draft?: boolean;
  limit?: number;
}

export interface ImapMessage {
  mailbox: string;
  uidValidity: number;
  uid: number;
}

export interface ImapMetadata {
  size: number;
  internalDate: string;
  flags: string[];
}

export type ImapArgument =
  | string
  | { atom: string }
  | { literal: ByteSource; binary?: boolean }
  | readonly ImapArgument[];

export type ImapResponse =
  | { line: string; continuation?: boolean; tagged?: boolean }
  | { data: Uint8Array };

export interface ImapResult {
  lines: string[];
  completion: string;
}

export interface ImapCopyResult extends ImapResult {
  copyUid?: { uidValidity: number; source: string; destination: string };
}

export interface ImapTarget {
  mailbox: string;
  uidValidity: number;
}

export interface ImapSelection extends ImapTarget, ImapResult {
  readOnly: boolean;
  exists: number;
  highestModSeq?: string;
}

export interface ImapSelectOptions {
  condstore?: boolean;
  qresync?: { uidValidity: number; modSeq: string; knownUids?: string };
}

export type ImapStatusItem =
  | "MESSAGES"
  | "UNSEEN"
  | "RECENT"
  | "DELETED"
  | "SIZE"
  | "UIDNEXT"
  | "UIDVALIDITY"
  | "HIGHESTMODSEQ"
  | "DELETED-STORAGE";

export interface ImapListOptions {
  reference?: string;
  patterns?: string[];
  select?: ("SUBSCRIBED" | "REMOTE" | "RECURSIVEMATCH" | "SPECIAL-USE")[];
  return?: ("CHILDREN" | "SUBSCRIBED" | "SPECIAL-USE")[];
  status?: ImapStatusItem[];
}

export type ImapMessages = ImapMessage | (ImapTarget & { uids: number[] });
export type ImapChange = "add" | "remove" | "replace";

export type ImapFetchItem =
  | "UID"
  | "BODY"
  | "BODYSTRUCTURE"
  | "FLAGS"
  | "ENVELOPE"
  | "INTERNALDATE"
  | "RFC822.SIZE"
  | "MODSEQ"
  | "X-GM-MSGID"
  | "X-GM-THRID"
  | "X-GM-LABELS"
  | {
      section: string;
      binary?: boolean;
      markSeen?: boolean;
      offset?: number;
      count?: number;
    }
  | { binarySize: string };

export type ImapCriteria = readonly ImapArgument[];

export interface ImapSession {
  capabilities(): Promise<string[]>;
  enable(capabilities: string[]): Promise<string[]>;
  noop(): Promise<ImapResult>;
  logout(): Promise<void>;
  list(options?: ImapListOptions): AsyncIterable<ImapResponse>;
  namespace(): Promise<ImapResult>;
  status(mailbox: string, items: ImapStatusItem[]): Promise<ImapResult>;
  subscribe(mailbox: string): Promise<ImapResult>;
  unsubscribe(mailbox: string): Promise<ImapResult>;
  createMailbox(mailbox: string, specialUse?: string[]): Promise<ImapResult>;
  renameMailbox(mailbox: string, to: string): Promise<ImapResult>;
  deleteMailbox(mailbox: string): Promise<ImapResult>;
  select(mailbox: string, options?: ImapSelectOptions): Promise<ImapSelection>;
  examine(mailbox: string, options?: ImapSelectOptions): Promise<ImapSelection>;
  unselect(): Promise<ImapResult>;
  closeMailbox(target: ImapTarget): Promise<ImapResult>;
  expunge(target: ImapTarget): Promise<ImapResult>;
  uidExpunge(messages: ImapMessages): Promise<ImapResult>;
  storeFlags(
    messages: ImapMessages,
    change: ImapChange,
    flags: string[],
    unchangedSince?: string,
  ): Promise<ImapResult>;
  copy(messages: ImapMessages, to: string): Promise<ImapCopyResult>;
  move(messages: ImapMessages, to: string): Promise<ImapCopyResult>;
  append(
    mailbox: string,
    source: ByteSource,
    options?: { flags?: string[]; internalDate?: string; binary?: boolean },
  ): Promise<ImapResult & { message?: ImapMessage }>;
  uidSearch(
    target: ImapTarget,
    criteria: ImapCriteria,
    returns?: ("MIN" | "MAX" | "ALL" | "COUNT" | "SAVE")[],
  ): AsyncIterable<ImapResponse>;
  fetch(
    messages: ImapMessages,
    items: ImapFetchItem[],
    options?: { changedSince?: string; vanished?: boolean },
  ): AsyncIterable<ImapResponse>;
  idle(timeoutMs: number): Promise<ImapResult>;
  sort(
    target: ImapTarget,
    keys: string[],
    criteria: ImapCriteria,
    charset?: string,
  ): AsyncIterable<ImapResponse>;
  thread(
    target: ImapTarget,
    algorithm: "REFERENCES" | "ORDEREDSUBJECT" | "REFS",
    criteria: ImapCriteria,
    charset?: string,
  ): AsyncIterable<ImapResponse>;
  getQuota(root: string): Promise<ImapResult>;
  getQuotaRoot(mailbox: string): Promise<ImapResult>;
  setQuota(root: string, limits: Record<string, number>): Promise<ImapResult>;
  getAcl(mailbox: string): Promise<ImapResult>;
  setAcl(
    mailbox: string,
    identifier: string,
    rights: string,
  ): Promise<ImapResult>;
  deleteAcl(mailbox: string, identifier: string): Promise<ImapResult>;
  listRights(mailbox: string, identifier: string): Promise<ImapResult>;
  myRights(mailbox: string): Promise<ImapResult>;
  getMetadata(
    mailbox: string,
    entries: string[],
    depth?: 0 | 1 | "infinity",
  ): AsyncIterable<ImapResponse>;
  setMetadata(
    mailbox: string,
    entries: Record<string, string | ByteSource | null>,
  ): Promise<ImapResult>;
  gmailSearch(target: ImapTarget, query: string): AsyncIterable<ImapResponse>;
  storeLabels(
    messages: ImapMessages,
    change: ImapChange,
    labels: string[],
  ): Promise<ImapResult>;
  command(
    name: string,
    args?: readonly ImapArgument[],
  ): AsyncIterable<ImapResponse>;
  listMailboxes(): Promise<ImapMailbox[]>;
  search(query: ImapQuery): AsyncIterable<ImapMessage>;
  fetchMetadata(message: ImapMessage): Promise<ImapMetadata>;
  fetchRaw(message: ImapMessage): ByteStream;
  close(): Promise<void>;
}

export interface Services {
  readonly imap: {
    connect(connection: ImapConnection): Promise<ImapSession>;
  };
}

function account(connection: ImapConnection): ImapConnection {
  const { host, port, security, username, credential, auth, idleTimeoutMs } =
    connection;
  if (
    idleTimeoutMs !== undefined &&
    (!Number.isInteger(idleTimeoutMs) ||
      idleTimeoutMs < 1 ||
      idleTimeoutMs > 1_800_000)
  )
    throw serviceError("ipc_invalid_arguments");
  return {
    host,
    port,
    security,
    username,
    credential,
    ...(auth === undefined ? {} : { auth }),
    ...(idleTimeoutMs === undefined ? {} : { idleTimeoutMs }),
  };
}

interface Page<T> {
  id: string | null;
  value: T;
}

export function session(call: ProtocolCall, id: string): ImapSession {
  let closed = false;
  let busy = false;
  let failed = false;

  function ensureOpen() {
    if (closed || failed) throw serviceError("native.plugins.imapFailed");
  }

  async function send<T>(action: string, input: unknown): Promise<T> {
    if (action !== "close") ensureOpen();
    if (busy) throw serviceError("native.plugins.networkLimit");
    busy = true;
    try {
      return await call<T>(action, input);
    } catch (error) {
      failed = true;
      throw error;
    } finally {
      busy = false;
    }
  }

  async function* pages<T>(action: string, input: unknown): AsyncIterable<T> {
    let page = await send<Page<T>>(action, input);
    while (true) {
      let advance = false;
      try {
        yield page.value;
        advance = true;
      } finally {
        if (!advance && page.id !== null && !closed)
          await send("release", { id: page.id }).catch(() => undefined);
      }
      if (page.id === null) return;
      page = await send<Page<T>>("next", { id: page.id });
    }
  }

  const extended = operations(call, id);
  async function* exchange(...args: Parameters<typeof extended.stream>) {
    ensureOpen();
    if (busy) throw serviceError("native.plugins.networkLimit");
    busy = true;
    let complete = false;
    try {
      for await (const response of extended.stream(...args)) {
        if ("line" in response && response.tagged) complete = true;
        yield response;
      }
    } finally {
      if (!complete) {
        closed = true;
        await call("close", { id }).catch(() => undefined);
      }
      busy = false;
    }
  }

  return {
    ...extended.methods(exchange, () => {
      closed = true;
    }),
    listMailboxes: () => send("listMailboxes", { id }),
    async *search({ limit, ...query }) {
      if (limit !== undefined && (!Number.isSafeInteger(limit) || limit < 1))
        throw serviceError("native.plugins.networkLimit");
      let count = 0;
      for await (const { uidValidity, uids } of pages<{
        uidValidity: number;
        uids: number[];
      }>("search", { id, query })) {
        for (const uid of uids) {
          ensureOpen();
          yield { mailbox: query.mailbox, uidValidity, uid };
          if (++count === limit) return;
        }
      }
    },
    fetchMetadata: (message) => send("fetchMetadata", { id, message }),
    fetchRaw(message) {
      return managedStream(
        (async function* () {
          for await (const data of pages<string>("fetchRaw", { id, message })) {
            if (data !== "")
              yield decodeBytes(data, 512 * 1024, "native.plugins.imapFailed");
          }
        })(),
      );
    },
    async close() {
      if (closed) return;
      await send("close", { id });
      closed = true;
    },
  };
}

export function create(call: ProtocolCall): Services {
  return {
    imap: {
      async connect(connection) {
        const { id } = await call<{ id: string }>("connect", {
          connection: account(connection),
        });
        return bindConnection(session(call, id), (request) =>
          session(protocolCall("imap", request), id),
        );
      },
    },
  };
}
