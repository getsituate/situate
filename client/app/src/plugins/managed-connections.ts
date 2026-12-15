import {
  connectionBinding,
  type ConnectionRequest,
  type Rebind,
} from "./connection-binding";
import { binaryNetwork } from "./network";
import { serviceError } from "./protocols/errors";
import {
  create as httpServices,
  type HttpOptions,
  type HttpResponse,
} from "./protocols/http";
import {
  create as imapServices,
  type ImapConnection,
  type ImapSession,
} from "./protocols/imap";
import {
  create as pop3Services,
  type Pop3Connection,
  type Pop3Session,
} from "./protocols/pop3";
import {
  create as outboxServices,
  type SmtpConnection,
  type SmtpSession,
} from "./protocols/outbox";
import { protocolCall } from "./protocols/transport";
import {
  create as websocketServices,
  type WebSocketOptions,
  type WebSocketConnection,
} from "./protocols/websocket";
import type {
  PluginSocket,
  PluginSocketAddress,
  PluginTlsOptions,
} from "./types";

export interface ConnectionOpeners {
  pop3: { connect(settings: Pop3Connection): Promise<Pop3Session> };
  smtp: { connect(settings: SmtpConnection): Promise<SmtpSession> };
  imap: { connect(settings: ImapConnection): Promise<ImapSession> };
  http: { request(options: HttpOptions): Promise<HttpResponse> };
  websocket: {
    connect(
      url: string,
      options?: WebSocketOptions,
    ): Promise<WebSocketConnection>;
  };
  network: {
    connectTcp(address: PluginSocketAddress): Promise<PluginSocket>;
    connectTls(
      address: PluginSocketAddress & PluginTlsOptions,
    ): Promise<PluginSocket>;
  };
}

type Connection =
  | ImapSession
  | Pop3Session
  | SmtpSession
  | HttpResponse
  | WebSocketConnection
  | PluginSocket;

declare const resource: unique symbol;
export interface ConnectionLease<T extends Connection> {
  readonly [resource]: T;
}

export interface ConnectionOptions {
  account: string;
  idleTimeoutMs?: number;
}

interface Binding<T extends Connection> {
  id: string;
  rebind: Rebind<T>;
}

const leases = new WeakMap<object, Binding<Connection>>();

function binding<T extends Connection>(lease: ConnectionLease<T>): Binding<T> {
  const entry = leases.get(lease);
  if (!entry) throw serviceError("ipc_invalid_arguments");
  return entry as Binding<T>;
}

function openers(
  request: ConnectionRequest,
  signal: AbortSignal,
  idleTimeoutMs: number,
) {
  const { pop3 } = pop3Services(protocolCall("pop3", request));
  const { smtp } = outboxServices(protocolCall("outbox", request));
  const { imap } = imapServices(protocolCall("imap", request));
  const { websocket } = websocketServices(protocolCall("websocket", request));
  const { http } = httpServices(protocolCall("http", request));
  const network = binaryNetwork(request, signal);
  let opening: Promise<Connection> | undefined;
  let completedHttpWrite = false;
  function once<Args extends unknown[], T extends Connection>(
    connect: (...args: Args) => Promise<T>,
  ) {
    return (...args: Args) => {
      if (opening) throw serviceError("native.plugins.networkLimit");
      const pending = connect(...args);
      opening = pending;
      return pending;
    };
  }
  return {
    services: {
      pop3: { connect: once(pop3.connect) },
      smtp: { connect: once(smtp.connect) },
      imap: {
        connect: once((settings: ImapConnection) =>
          imap.connect({ idleTimeoutMs, ...settings }),
        ),
      },
      websocket: { connect: once(websocket.connect) },
      http: {
        request: once(async (options: HttpOptions) => {
          const method = options.method ?? "GET";
          const response = await http.request(options);
          completedHttpWrite = ![
            "GET",
            "HEAD",
            "OPTIONS",
            "PROPFIND",
            "REPORT",
            "SEARCH",
          ].includes(method);
          return response;
        }),
      },
      network: {
        connectTcp: once(network.connectTcp),
        connectTls: once(network.connectTls),
      },
    },
    opened: () => opening,
    completedHttpWrite: () => completedHttpWrite,
  };
}

export function managedConnections(
  call: ConnectionRequest,
  signal: AbortSignal,
) {
  const control = async <T>(request: Record<string, unknown>) =>
    call<T>({ operation: "connection", request });
  const scoped =
    (connectionId: string): ConnectionRequest =>
    (request) => {
      signal.throwIfAborted();
      return call({ ...request, connectionId });
    };
  return {
    connections: {
      async open<T extends Connection>(
        { account, idleTimeoutMs = 300_000 }: ConnectionOptions,
        connect: (services: ConnectionOpeners) => Promise<T>,
      ) {
        const id = await control<string>({
          action: "open",
          account,
          idleTimeoutMs,
        });
        const { services, opened, completedHttpWrite } = openers(
          scoped(id),
          signal,
          idleTimeoutMs,
        );
        try {
          const connection = await connect(services);
          const rebind = connectionBinding(connection);
          if (!rebind || connection !== (await opened()))
            throw serviceError("ipc_invalid_arguments");
          await call({
            operation: "connection",
            request: { action: "ready", id },
            ...(completedHttpWrite() && { httpWrite: true }),
          });
          const lease = Object.freeze({}) as ConnectionLease<T>;
          leases.set(lease, { id, rebind });
          return { lease, connection };
        } catch (error) {
          await control({ action: "release", id, account }).catch(
            () => undefined,
          );
          if (completedHttpWrite())
            throw serviceError("native.plugins.httpUncertain", "unknown");
          throw error;
        }
      },
      async resume<T extends Connection>(
        lease: ConnectionLease<T>,
        account: string,
      ): Promise<T> {
        const { id, rebind } = binding(lease);
        await control({ action: "resume", id, account });
        return rebind(scoped(id), signal);
      },
      async release(
        lease: ConnectionLease<Connection>,
        account: string,
      ): Promise<void> {
        const { id } = binding(lease);
        await control({ action: "release", id, account });
        leases.delete(lease);
      },
    },
  };
}

export type ManagedConnectionServices = ReturnType<typeof managedConnections>;
