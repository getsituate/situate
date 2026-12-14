import { serviceError } from "./errors";
import { managedStream, decodeBytes, type ByteStream } from "./bytes";
import type { ProtocolCall } from "./transport";

export interface ImapConnection {
  host: string;
  port: number;
  security: "tls" | "starttls";
  username: string;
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

export interface ImapSession {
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
  const { host, port, security, username, credential, auth } = connection;
  return {
    host,
    port,
    security,
    username,
    credential,
    ...(auth === undefined ? {} : { auth }),
  };
}

interface Page<T> {
  id: string | null;
  value: T;
}

function session(call: ProtocolCall, id: string): ImapSession {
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

  return {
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
        return session(call, id);
      },
    },
  };
}
