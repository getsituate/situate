import { expect, it, vi } from "vitest";
import { createInvocationContext } from "./host";

it("forwards HTTP writes directly through native admission and strips extra operations", async () => {
  const request = vi.fn(async () => ({ status: 202, body: "accepted" }));
  const context = createInvocationContext(
    "admitted",
    new AbortController().signal,
    request,
    vi.fn(),
  );
  await expect(
    context.network.request({
      url: "https://example.invalid/items",
      method: "POST",
      body: "synthetic",
      operation: "credentialGet",
    } as Parameters<typeof context.network.request>[0]),
  ).resolves.toEqual({ status: 202, body: "accepted" });
  expect(request).toHaveBeenCalledExactlyOnceWith({
    operation: "http",
    url: "https://example.invalid/items",
    method: "POST",
    body: "synthetic",
  });
});

it("propagates native invocation rejection without retry or synthetic success", async () => {
  const request = vi.fn(async () => {
    throw new Error("native.plugins.unavailable");
  });
  const context = createInvocationContext(
    "admitted",
    new AbortController().signal,
    request,
    vi.fn(),
  );
  await expect(
    context.network.request({
      url: "https://example.invalid/items",
      method: "DELETE",
    }),
  ).rejects.toThrow("native.plugins.unavailable");
  expect(request).toHaveBeenCalledOnce();
});

const url = "https://example.invalid/items";
const address = { host: "example.invalid", port: 443 };
const limit = 1024 * 1024;

function service() {
  const request = vi.fn<(input: Record<string, unknown>) => Promise<unknown>>();
  const controller = new AbortController();
  const { network } = createInvocationContext(
    "admitted",
    controller.signal,
    request,
    vi.fn(),
  );
  return { request, network, controller };
}

it("keeps binary HTTP distinct from text and forwards only the selected bytes", async () => {
  const { network, request } = service();
  request
    .mockResolvedValueOnce({ status: 201, bodyBase64: "/wA=", extra: true })
    .mockResolvedValueOnce({ status: 204, bodyBase64: "" });
  const input = {
    url,
    method: "POST" as const,
    headers: { Accept: "image/png" },
    body: new Uint8Array([5, 0, 255, 7]).subarray(1, 3),
    operation: "http",
    bodyBase64: "AQ==",
  };
  await expect(network.requestBytes(input)).resolves.toStrictEqual({
    status: 201,
    body: new Uint8Array([255, 0]),
  });
  await expect(network.requestBytes({ url })).resolves.toStrictEqual({
    status: 204,
    body: new Uint8Array(),
  });
  expect(request.mock.calls).toStrictEqual([
    [
      {
        operation: "httpBytes",
        url,
        method: "POST",
        headers: input.headers,
        bodyBase64: "AP8=",
      },
    ],
    [{ operation: "httpBytes", url, method: "GET" }],
  ]);
});

it.each(["connectTcp", "connectTls"] as const)(
  "keeps %s private and distinguishes short reads from EOF",
  async (method) => {
    const { network, request } = service();
    request
      .mockResolvedValueOnce({ socketId: "native", extra: true })
      .mockResolvedValueOnce(null)
      .mockResolvedValueOnce({ dataBase64: "AP8=" })
      .mockResolvedValueOnce({ dataBase64: null })
      .mockResolvedValueOnce(null);
    const input = {
      ...address,
      operation: "http",
      tls: method === "connectTcp",
      socketId: "other",
      verify: false,
    };
    const socket = await network[method](input);
    expect(Object.isFrozen(socket)).toBe(true);
    expect(Object.keys(socket).sort()).toEqual(["close", "read", "write"]);
    await expect(socket.write(new Uint8Array([255]))).resolves.toBeUndefined();
    await expect(socket.read(3)).resolves.toStrictEqual(
      new Uint8Array([0, 255]),
    );
    await expect(socket.read(1)).resolves.toBeNull();
    await expect(
      Promise.all([socket.close(), socket.close()]),
    ).resolves.toEqual([undefined, undefined]);
    await expect(socket.read(1)).rejects.toThrow();
    await expect(socket.write(new Uint8Array([1]))).rejects.toThrow();
    expect(request.mock.calls).toStrictEqual([
      [
        {
          operation: "socketConnect",
          ...address,
          tls: method === "connectTls",
        },
      ],
      [{ operation: "socketWrite", socketId: "native", dataBase64: "/w==" }],
      [{ operation: "socketRead", socketId: "native", maxBytes: 3 }],
      [{ operation: "socketRead", socketId: "native", maxBytes: 1 }],
      [{ operation: "socketClose", socketId: "native" }],
    ]);
  },
);

it("rejects invalid byte inputs and read bounds before dispatch", async () => {
  const { network, request } = service();
  request.mockResolvedValueOnce({ socketId: "native" });
  const socket = await network.connectTcp(address);
  for (const n of [0, -1, 1.5, NaN, Infinity, limit + 1])
    await expect(socket.read(n)).rejects.toThrow();
  for (const value of [
    "AQ==",
    [1],
    null,
    new Uint16Array(1),
    new Uint8Array(limit + 1),
  ]) {
    const body = value as Uint8Array;
    await expect(network.requestBytes({ url, body })).rejects.toThrow();
    await expect(socket.write(body)).rejects.toThrow();
  }
  expect(request).toHaveBeenCalledOnce();
});

it("accepts exactly 1 MiB and checks decoded length even when encoded lengths match", async () => {
  const { network, request } = service();
  const bytes = new Uint8Array(limit);
  const prefix = "A".repeat(4 * Math.floor(limit / 3));
  request
    .mockResolvedValueOnce({ status: 200, bodyBase64: prefix + "AA==" })
    .mockResolvedValueOnce({ status: 200, bodyBase64: prefix + "AAA=" });
  const result = await network.requestBytes({ url, body: bytes });
  expect(result.body.length).toBe(limit);
  expect(request.mock.calls[0][0].bodyBase64).toBe(prefix + "AA==");
  await expect(network.requestBytes({ url })).rejects.toThrow(
    "native.plugins.networkLimit",
  );
});

it.each(["AQ", "AQ==\n", "AR==", "_w==", null, 42])(
  "rejects noncanonical byte replies (%j)",
  async (bodyBase64) => {
    const { network, request } = service();
    request.mockResolvedValueOnce({ status: 200, bodyBase64 });
    await expect(network.requestBytes({ url })).rejects.toThrow();
    expect(request).toHaveBeenCalledOnce();
  },
);

it("rejects oversized reads and never replays failed writes or closes", async () => {
  const { network, request } = service();
  request
    .mockResolvedValueOnce({ socketId: "native" })
    .mockResolvedValueOnce({ dataBase64: "AP8=" })
    .mockRejectedValue(new Error("uncertain"));
  const socket = await network.connectTls(address);
  await expect(socket.read(1)).rejects.toThrow("native.plugins.networkLimit");
  await expect(socket.write(new Uint8Array([1]))).rejects.toThrow("uncertain");
  await expect(socket.close()).rejects.toThrow("uncertain");
  await expect(socket.close()).rejects.toThrow("uncertain");
  expect(request).toHaveBeenCalledTimes(4);
});

it("discards late replies and denies retained methods after cancellation", async () => {
  const { network, request, controller } = service();
  request
    .mockResolvedValueOnce({ socketId: "native" })
    .mockResolvedValueOnce({ dataBase64: "AQ==" });
  const socket = await network.connectTcp(address);
  const late = socket.read(1);
  controller.abort();
  await expect(late).rejects.toThrow();
  await expect(network.requestBytes({ url })).rejects.toThrow();
  await expect(network.connectTls(address)).rejects.toThrow();
  await expect(socket.write(new Uint8Array([1]))).rejects.toThrow();
  await expect(socket.close()).rejects.toThrow();
  expect(request).toHaveBeenCalledTimes(2);
});
