import { expect, it, vi } from "vitest";
import { bindConnection, type ConnectionRequest } from "./connection-binding";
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
    async ({ network }) => {
      const socket = await network.connectTcp(address);
      return bindConnection(socket, (request) => ({
        ...socket,
        read: (maxBytes) =>
          request({ operation: "socketRead", socketId: "socket-1", maxBytes }),
      }));
    },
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
    .mockResolvedValueOnce(new Uint8Array([5]))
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
