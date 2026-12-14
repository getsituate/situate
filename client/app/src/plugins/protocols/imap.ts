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

export interface ImapFilters {
  mailbox: string;
  unseen?: boolean;
  subject?: string;
  from?: string;
}

export interface ImapQuery extends ImapFilters {
  limit: number;
}

export interface ImapPage {
  uidValidity: number;
  uids: number[];
}

export interface ImapMatches {
  uidValidity: number;
  uids: number[];
  truncated: boolean;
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

export interface Services {
  readonly imap: {
    listMailboxes(connection: ImapConnection): Promise<ImapMailbox[]>;
    search(connection: ImapConnection, query: ImapQuery): Promise<ImapMatches>;
    searchPages(
      connection: ImapConnection,
      query: ImapFilters,
    ): AsyncIterable<ImapPage>;
    streamRaw(
      connection: ImapConnection,
      message: ImapMessage,
    ): AsyncIterable<Uint8Array>;
    fetchMetadata(
      connection: ImapConnection,
      message: ImapMessage,
    ): Promise<ImapMetadata>;
    fetchRaw(
      connection: ImapConnection,
      message: ImapMessage,
    ): Promise<Uint8Array>;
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

function decode(dataBase64: string): Uint8Array {
  return Uint8Array.from(atob(dataBase64), (char) => char.charCodeAt(0));
}

export function create(call: ProtocolCall): Services {
  async function* pages<T>(action: string, input: unknown): AsyncIterable<T> {
    let page = await call<Page<T>>(action, input);
    while (true) {
      let advance = false;
      try {
        yield page.value;
        advance = true;
      } finally {
        // The cursor may have expired while the consumer processed the page.
        if (!advance && page.id !== null)
          await call("close", { id: page.id }).catch(() => undefined);
      }
      if (page.id === null) return;
      page = await call<Page<T>>("next", { id: page.id });
    }
  }

  return {
    imap: {
      listMailboxes: (connection) =>
        call("listMailboxes", { connection: account(connection) }),
      search: (connection, query) =>
        call("search", { connection: account(connection), query }),
      searchPages: (connection, query) =>
        pages<ImapPage>("searchPages", {
          connection: account(connection),
          query,
        }),
      async *streamRaw(connection, message) {
        for await (const data of pages<string>("streamRaw", {
          connection: account(connection),
          message,
        })) {
          if (data.length) yield decode(data);
        }
      },
      fetchMetadata: (connection, message) =>
        call("fetchMetadata", { connection: account(connection), message }),
      async fetchRaw(connection, message) {
        const { dataBase64 } = await call<{ dataBase64: string }>("fetchRaw", {
          connection: account(connection),
          message,
        });
        return decode(dataBase64);
      },
    },
  };
}
