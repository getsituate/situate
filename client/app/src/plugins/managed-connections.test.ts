import { expect, it, vi } from "vitest";
import type { ConnectionRequest } from "./connection-binding";
import { createInvocationContext } from "./host";
import { managedConnections } from "./managed-connections";
import { serviceError } from "./protocols/errors";

function invocation() {
  const controller = new AbortController();
  const send = vi.fn<(request: Record<string, unknown>) => Promise<unknown>>();
  const call: ConnectionRequest = <T>(request: Record<string, unknown>) => {
    controller.signal.throwIfAborted();
    return send(request) as Promise<T>;
  };
  return { ...managedConnections(call, controller.signal), controller, send };
}

const address = { host: "test.invalid", port: 1234 };

it("uses a fresh invocation to resume without connecting again or serializing the lease", async () => {
  const first = invocation();
  first.send
    .mockResolvedValueOnce("lease-1")
    .mockResolvedValueOnce({ socketId: "socket-1" })
    .mockResolvedValueOnce(null);
  const { connection, lease } = await first.connections.open(
    { account: "one", idleTimeoutMs: 2000 },
    ({ network }) => network.connectTcp(address),
  );
  expect(first.send.mock.calls.map(([request]) => request)).toEqual([
    {
      operation: "connection",
      request: { action: "open", account: "one", idleTimeoutMs: 2000 },
    },
    {
      operation: "socketConnect",
      ...address,
      tls: false,
      connectionId: "lease-1",
    },
    { operation: "connection", request: { action: "ready", id: "lease-1" } },
  ]);
  expect(JSON.stringify(lease)).toBe("{}");
  first.controller.abort();
  const next = invocation();
  next.send
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce({ dataBase64: "BQ==" })
    .mockResolvedValueOnce(null);
  await expect(
    next.connections.resume(structuredClone(lease), "one"),
  ).rejects.toThrow("ipc_invalid_arguments");
  const resumed = await next.connections.resume(lease, "one");
  await expect(connection.read(1)).rejects.toThrow();
  await expect(resumed.read(1)).resolves.toEqual(new Uint8Array([5]));
  await next.connections.release(lease, "one");
  await expect(next.connections.resume(lease, "one")).rejects.toThrow(
    "ipc_invalid_arguments",
  );
  expect(next.send.mock.calls.map(([request]) => request)).toEqual([
    {
      operation: "connection",
      request: { action: "resume", id: "lease-1", account: "one" },
    },
    {
      operation: "socketRead",
      socketId: "socket-1",
      maxBytes: 1,
      connectionId: "lease-1",
    },
    {
      operation: "connection",
      request: { action: "release", id: "lease-1", account: "one" },
    },
  ]);
});

it("resumes POP3 and SMTP with the original session IDs and no implicit commit or submission", async () => {
  const first = invocation();
  first.send
    .mockResolvedValueOnce("source")
    .mockResolvedValueOnce({ id: "drop" })
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce("outgoing")
    .mockResolvedValueOnce({ id: "transfer", capabilities: ["DSN"] })
    .mockResolvedValueOnce(null);
  const account = "mail";
  const settings = {
    host: "mail.invalid",
    username: "test",
    credential: "one",
    security: "tls" as const,
  };
  const source = await first.connections.open({ account }, ({ pop3 }) =>
    pop3.connect({ ...settings, port: 995 }),
  );
  const outgoing = await first.connections.open({ account }, ({ smtp }) =>
    smtp.connect({ ...settings, port: 465 }),
  );
  first.controller.abort();
  const next = invocation();
  const drop = await next.connections.resume(source.lease, account);
  await drop.rset();
  const transport = await next.connections.resume(outgoing.lease, account);
  expect(transport.capabilities).toEqual(["DSN"]);
  await transport.noop();
  expect(next.send.mock.calls.map(([r]) => r)).toEqual([
    {
      operation: "connection",
      request: { action: "resume", account, id: "source" },
    },
    {
      operation: "protocol",
      protocol: "pop3",
      connectionId: "source",
      request: { action: "rset", input: { id: "drop" } },
    },
    {
      operation: "connection",
      request: { action: "resume", account, id: "outgoing" },
    },
    {
      operation: "protocol",
      protocol: "outbox",
      connectionId: "outgoing",
      request: { action: "noop", input: { id: "transfer" } },
    },
  ]);
});

it("resumes IMAP, WebSocket and HTTP without reconnecting or repeating an upload", async () => {
  const request = vi.fn();
  const first = new AbortController();
  const host = createInvocationContext("first", first.signal, request, vi.fn());
  const options = { account: "team", idleTimeoutMs: 120000 };
  request
    .mockResolvedValueOnce("mail")
    .mockResolvedValueOnce({ id: "inbox" })
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce("events")
    .mockResolvedValueOnce({ socketId: 7, protocol: "updates" })
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce("download")
    .mockResolvedValueOnce({ id: "body", status: 201, headers: {} })
    .mockResolvedValueOnce(null);
  const mail = await host.connections.open(options, ({ imap }) =>
    imap.connect({
      host: "mail.invalid",
      port: 993,
      username: "test",
      credential: "one",
      security: "tls",
    }),
  );
  expect(request.mock.calls[1][0].request.input.connection.idleTimeoutMs).toBe(
    120000,
  );
  const events = await host.connections.open(options, ({ websocket }) =>
    websocket.connect("wss://test.invalid/", { protocols: ["updates"] }),
  );
  const download = await host.connections.open(options, ({ http }) =>
    http.request({
      url: "https://test.invalid/",
      method: "POST",
      body: "hello",
    }),
  );
  first.abort();
  const next = vi
    .fn()
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce([{ name: "INBOX", attributes: [] }])
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce("b2s=")
    .mockResolvedValueOnce(null);
  const { connections } = createInvocationContext(
    "second",
    new AbortController().signal,
    next,
    vi.fn(),
  );
  const inbox = await connections.resume(mail.lease, "team");
  expect(await inbox.listMailboxes()).toEqual([
    { name: "INBOX", attributes: [] },
  ]);
  const channel = await connections.resume(events.lease, "team");
  expect(channel.protocol).toBe("updates");
  await channel.send("ping");
  const response = await connections.resume(download.lease, "team");
  expect(response.status).toBe(201);
  expect(await response.text()).toBe("ok");
  expect(
    next.mock.calls.map(([call]) => [call.connectionId, call.request.action]),
  ).toEqual([
    [undefined, "resume"],
    ["mail", "listMailboxes"],
    [undefined, "resume"],
    ["events", "send"],
    [undefined, "resume"],
    ["download", "read"],
    ["download", "read"],
  ]);
});

it("does not retry a failed setup or hide its uncertain outcome when cleanup fails", async () => {
  const { connections, send } = invocation();
  const failure = serviceError("native.plugins.httpUncertain", "unknown");
  send
    .mockResolvedValueOnce("id")
    .mockRejectedValueOnce(failure)
    .mockRejectedValueOnce(new Error("cancelled"));
  await expect(
    connections.open({ account: "one" }, ({ http }) =>
      http.request({
        url: "https://test.invalid/",
        method: "POST",
        body: "payload",
      }),
    ),
  ).rejects.toBe(failure);
  expect(send.mock.calls.map(([request]) => request.operation)).toEqual([
    "connection",
    "protocol",
    "connection",
  ]);
  expect(send).toHaveBeenLastCalledWith({
    operation: "connection",
    request: { action: "release", id: "id", account: "one" },
  });
});

it.each(["POST", "X-CUSTOM", "GET", "REPORT"])(
  "distinguishes completed %s requests from lease setup failure without replay",
  async (method) => {
    const { connections, send } = invocation();
    const timeout = serviceError("native.plugins.protocolTimeout");
    send
      .mockResolvedValueOnce("id")
      .mockResolvedValueOnce({ id: "response", status: 200, headers: {} })
      .mockRejectedValueOnce(timeout)
      .mockRejectedValueOnce(timeout);
    const opening = connections.open({ account: "one" }, ({ http }) =>
      http.request({ url: "https://test.invalid/", method }),
    );
    if (method === "GET" || method === "REPORT") {
      await expect(opening).rejects.toBe(timeout);
    } else {
      await expect(opening).rejects.toMatchObject({
        message: "native.plugins.httpUncertain",
        outcome: "unknown",
      });
      expect(send.mock.calls[2][0].httpWrite).toBe(true);
    }
    expect(send.mock.calls.map(([r]) => r.operation)).toEqual([
      "connection",
      "protocol",
      "connection",
      "connection",
    ]);
  },
);

it("preserves an uncertain append when the host already discarded the lease", async () => {
  const { connections, send } = invocation();
  const failure = serviceError("native.plugins.imapUncertain", "unknown");
  send
    .mockResolvedValueOnce("id")
    .mockResolvedValueOnce({ id: "imap" })
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce(null)
    .mockRejectedValueOnce(failure)
    .mockRejectedValue(serviceError("native.plugins.protocolTimeout"));
  const { connection } = await connections.open(
    { account: "one" },
    ({ imap }) =>
      imap.connect({
        host: "mail.invalid",
        port: 993,
        security: "tls",
        credential: "test",
        username: "test",
      }),
  );
  async function save() {
    try {
      await connection.append("Drafts", Uint8Array.of(1), {
        flags: ["\\Draft"],
      });
    } finally {
      await connection.close();
    }
  }
  await expect(save()).rejects.toBe(failure);
  expect(send).toHaveBeenCalledTimes(6);
});

it("keeps the transport outcome when cancellation also blocks cleanup", async () => {
  const { connections, controller, send } = invocation();
  const failure = serviceError("native.plugins.httpUncertain", "unknown");
  send.mockResolvedValueOnce("id").mockImplementationOnce(async () => {
    controller.abort();
    throw failure;
  });
  await expect(
    connections.open({ account: "one" }, ({ http }) =>
      http.request({ url: "https://test.invalid/", method: "POST" }),
    ),
  ).rejects.toBe(failure);
  expect(send).toHaveBeenCalledTimes(2);
});

it("rejects a second opener on the same lease", async () => {
  const { connections, send } = invocation();
  send
    .mockResolvedValueOnce("id")
    .mockResolvedValueOnce(1)
    .mockResolvedValueOnce(null);
  await expect(
    connections.open({ account: "one" }, async ({ websocket, network }) => {
      await websocket.connect("wss://test.invalid/");
      return network.connectTls(address);
    }),
  ).rejects.toThrow("native.plugins.networkLimit");
  expect(send.mock.calls.map(([request]) => request.operation)).toEqual([
    "connection",
    "protocol",
    "connection",
  ]);
});
