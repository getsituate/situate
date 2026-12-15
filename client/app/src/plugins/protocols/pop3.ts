import { decodeBytes, managedStream, type ByteStream } from "./bytes";
import { serviceError } from "./errors";
import { bindConnection } from "../connection-binding";
import { protocolCall, type ProtocolCall } from "./transport";

export interface Pop3Connection {
  host: string;
  port: number;
  security: "tls" | "starttls";
  username: string;
  credential: string;
  auth?: "password" | "xoauth2" | "oauth";
}

export interface Pop3Extension {
  name: string;
  args?: readonly string[];
  multiline: boolean;
}

export interface Pop3Session {
  capabilities(): Promise<{ name: string; args: string[] }[]>;
  stat(): Promise<{ count: number; size: number }>;
  list(message?: number): AsyncIterable<{ message: number; size: number }>;
  uidl(message?: number): AsyncIterable<{ message: number; uid: string }>;
  top(message: number, lines: number): ByteStream;
  retr(message: number): ByteStream;
  dele(message: number): Promise<void>;
  rset(): Promise<void>;
  noop(): Promise<void>;
  extension(
    command: Pop3Extension,
  ): Promise<{ status: string; lines: string[] }>;
  quit(): Promise<void>;
  disconnect(): Promise<void>;
}

export interface Services {
  readonly pop3: {
    connect(connection: Pop3Connection): Promise<Pop3Session>;
  };
}

interface Page<T> {
  value: T;
  done: boolean;
}

function session(call: ProtocolCall, id: string): Pop3Session {
  let closed = false;
  let busy = false;
  let streaming = false;

  function checkOpen() {
    if (closed) throw serviceError("native.plugins.pop3Failed");
  }

  async function send<T>(
    action: string,
    input: object = {},
    startStream = false,
  ): Promise<T> {
    checkOpen();
    if (busy || (streaming && action !== "next" && action !== "disconnect"))
      throw serviceError("native.plugins.networkLimit");
    busy = true;
    try {
      const value = await call<T>(action, { id, ...input });
      if (startStream) streaming = true;
      return value;
    } finally {
      busy = false;
      if (action === "quit" || action === "disconnect") closed = true;
    }
  }

  async function disconnect() {
    if (!closed) await send("disconnect");
  }

  async function* pages<T>(action: string, input: object) {
    let page = await send<Page<T>>(action, input, true);
    try {
      while (true) {
        yield page.value;
        if (page.done) return;
        page = await send<Page<T>>("next");
      }
    } finally {
      streaming = false;
      // A partial multiline reply has no safe command boundary.
      if (!page.done) await disconnect().catch(() => undefined);
    }
  }

  async function* entries<T>(action: string, message?: number) {
    if (message !== undefined && (!Number.isInteger(message) || message < 1))
      throw serviceError("ipc_invalid_arguments");
    for await (const rows of pages<T[]>(
      action,
      message === undefined ? {} : { message },
    )) {
      for (const row of rows) {
        checkOpen();
        yield row;
      }
    }
  }

  async function* bytes(action: string, input: object) {
    for await (const data of pages<string>(action, input)) {
      if (data !== "")
        yield decodeBytes(data, 512 * 1024, "native.plugins.pop3Failed");
    }
  }

  return {
    capabilities: () => send("capabilities"),
    stat: () => send("stat"),
    list: (message) => entries("list", message),
    uidl: (message) => entries("uidl", message),
    top: (message, lines) => managedStream(bytes("top", { message, lines })),
    retr: (message) => managedStream(bytes("retr", { message })),
    dele: (message) => send("dele", { message }),
    rset: () => send("rset"),
    noop: () => send("noop"),
    extension: ({ name, args = [], multiline }) =>
      send("extension", { name, args, multiline }),
    quit: () => send("quit"),
    disconnect,
  };
}

export function create(call: ProtocolCall): Services {
  return {
    pop3: {
      async connect({ host, port, security, username, credential, auth }) {
        const { id } = await call<{ id: string }>("connect", {
          connection: {
            host,
            port,
            security,
            username,
            credential,
            ...(auth === undefined ? {} : { auth }),
          },
        });
        return bindConnection(session(call, id), (request) =>
          session(protocolCall("pop3", request), id),
        );
      },
    },
  };
}
