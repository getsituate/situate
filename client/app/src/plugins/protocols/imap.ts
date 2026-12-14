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
  limit: number;
  unseen?: boolean;
  subject?: string;
  from?: string;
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

export function create(call: ProtocolCall): Services {
  return {
    imap: {
      listMailboxes: (connection) =>
        call("listMailboxes", { connection: account(connection) }),
      search: (connection, query) =>
        call("search", { connection: account(connection), query }),
      fetchMetadata: (connection, message) =>
        call("fetchMetadata", { connection: account(connection), message }),
      async fetchRaw(connection, message) {
        const { dataBase64 } = await call<{ dataBase64: string }>("fetchRaw", {
          connection: account(connection),
          message,
        });
        return Uint8Array.from(atob(dataBase64), (char) => char.charCodeAt(0));
      },
    },
  };
}
