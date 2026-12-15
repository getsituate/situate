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
    expect(Object.keys(socket).sort()).toEqual([
      "alpnProtocol",
      "close",
      "read",
      "startTls",
      "write",
    ]);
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

function deferred() {
  let resolve!: (value: unknown) => void;
  const promise = new Promise<unknown>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

const security = {
  alpnProtocols: ["h2", "http/1.1"],
  clientIdentity: {
    certificateCredential: "chain",
    privateKeyCredential: "key",
  },
  timeoutMs: 120000,
};

it("passes only named credentials and offered protocols and retains the negotiated ALPN", async () => {
  const { network, request } = service();
  request.mockResolvedValueOnce({ socketId: "native", alpnProtocol: "h2" });
  const input = {
    ...address,
    ...security,
    clientIdentity: { ...security.clientIdentity, privateKey: "not forwarded" },
    verify: false,
    socketId: "other",
  };
  const socket = await network.connectTls(input);
  expect(socket.alpnProtocol).toBe("h2");
  await expect(socket.startTls()).rejects.toThrow();
  expect(request).toHaveBeenCalledExactlyOnceWith({
    operation: "socketConnect",
    ...address,
    tls: true,
    ...security,
  });
});

it("upgrades the same connection exclusively and rejects a second handshake", async () => {
  const { network, request } = service();
  const handshake = deferred();
  request
    .mockResolvedValueOnce({ socketId: "native" })
    .mockReturnValueOnce(handshake.promise);
  const socket = await network.connectTcp(address);
  expect(socket.alpnProtocol).toBeNull();
  const upgrade = socket.startTls({
    ...security,
    host: "other.invalid",
    operation: "http",
  } as typeof security);
  await expect(socket.read(1)).rejects.toThrow();
  await expect(socket.write(new Uint8Array([0]))).rejects.toThrow();
  await expect(socket.startTls()).rejects.toThrow();
  expect(request).toHaveBeenLastCalledWith({
    operation: "socketStartTls",
    socketId: "native",
    ...security,
  });
  handshake.resolve({ alpnProtocol: "http/1.1" });
  await expect(upgrade).resolves.toBe("http/1.1");
  expect(socket.alpnProtocol).toBe("http/1.1");
  await expect(socket.startTls()).rejects.toThrow();
  expect(request).toHaveBeenCalledTimes(2);
});

it("allows a write during a long read but rejects concurrent operations in the same direction", async () => {
  const { network, request } = service();
  const read = deferred();
  const write = deferred();
  request
    .mockResolvedValueOnce({ socketId: "native" })
    .mockReturnValueOnce(read.promise)
    .mockReturnValueOnce(write.promise);
  const socket = await network.connectTcp({ ...address, timeoutMs: 1000 });
  const pending = socket.read(1, 86400000);
  await expect(socket.read(1)).rejects.toThrow();
  await expect(socket.startTls()).rejects.toThrow();
  const sent = socket.write(new Uint8Array([1]), 3000);
  await expect(socket.write(new Uint8Array([1]))).rejects.toThrow();
  expect(request.mock.calls).toEqual([
    [{ operation: "socketConnect", ...address, tls: false, timeoutMs: 1000 }],
    [
      {
        operation: "socketRead",
        socketId: "native",
        maxBytes: 1,
        timeoutMs: 86400000,
      },
    ],
    [
      {
        operation: "socketWrite",
        socketId: "native",
        dataBase64: "AQ==",
        timeoutMs: 3000,
      },
    ],
  ]);
  write.resolve(null);
  await sent;
  read.resolve({ dataBase64: "Ag==" });
  await expect(pending).resolves.toEqual(new Uint8Array([2]));
});

it("rejects invalid deadlines without dispatching socket operations", async () => {
  const { network, request } = service();
  request.mockResolvedValueOnce({ socketId: "native" });
  const socket = await network.connectTcp(address);
  for (const timeoutMs of [0, -1, 1.5, NaN, Infinity, 86400001]) {
    await expect(
      network.connectTls({ ...address, timeoutMs }),
    ).rejects.toThrow();
    await expect(socket.read(1, timeoutMs)).rejects.toThrow();
    await expect(
      socket.write(new Uint8Array([1]), timeoutMs),
    ).rejects.toThrow();
  }
  expect(request).toHaveBeenCalledOnce();
});

it.each(["failure", "cancel", "unoffered"])(
  "never resumes plaintext after a TLS %s",
  async (cause) => {
    const { network, request, controller } = service();
    request.mockResolvedValueOnce({ socketId: "native" });
    const socket = await network.connectTcp(address);
    if (cause === "failure")
      request.mockRejectedValueOnce(new Error("native.plugins.tlsFailed"));
    else
      request.mockResolvedValueOnce({
        alpnProtocol: cause === "cancel" ? "h2" : "other",
      });
    const pending = socket.startTls(security);
    if (cause === "cancel") controller.abort();
    await expect(pending).rejects.toThrow();
    await expect(socket.write(new Uint8Array([1]))).rejects.toThrow();
    await expect(socket.read(1)).rejects.toThrow();
    expect(socket.alpnProtocol).toBeNull();
    expect(request).toHaveBeenCalledTimes(2);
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
    await expect(socket.write(value as Uint8Array)).rejects.toThrow();
  }
  expect(request).toHaveBeenCalledOnce();
});

it("accepts exactly 1 MiB and checks decoded length even when encoded lengths match", async () => {
  const { network, request } = service();
  const bytes = new Uint8Array(limit);
  const prefix = "A".repeat(4 * Math.floor(limit / 3));
  request
    .mockResolvedValueOnce({ socketId: "native" })
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce({ dataBase64: prefix + "AA==" })
    .mockResolvedValueOnce({ dataBase64: prefix + "AAA=" });
  const socket = await network.connectTcp(address);
  await socket.write(bytes);
  expect(request.mock.calls[1][0].dataBase64).toBe(prefix + "AA==");
  expect(await socket.read(limit)).toHaveLength(limit);
  await expect(socket.read(limit)).rejects.toThrow(
    "native.plugins.networkLimit",
  );
});

it.each(["AQ", "AQ==\n", "AR==", "_w==", 42])(
  "rejects noncanonical byte replies (%j)",
  async (dataBase64) => {
    const { network, request } = service();
    request
      .mockResolvedValueOnce({ socketId: "native" })
      .mockResolvedValueOnce({ dataBase64 });
    const socket = await network.connectTcp(address);
    await expect(socket.read(4)).rejects.toThrow();
    expect(request).toHaveBeenCalledTimes(2);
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
  await expect(socket.write(new Uint8Array([1]))).rejects.toThrow(
    "native.plugins.networkFailed",
  );
  await expect(socket.close()).rejects.toThrow("uncertain");
  await expect(socket.close()).rejects.toThrow("uncertain");
  expect(request).toHaveBeenCalledTimes(4);
});

it("reports an uncertain outcome when cancellation races a submitted write", async () => {
  const { network, request, controller } = service();
  request
    .mockResolvedValueOnce({ socketId: "native" })
    .mockResolvedValueOnce(null);
  const socket = await network.connectTcp(address);
  const sent = socket.write(new Uint8Array([1]));
  controller.abort();
  await expect(sent).rejects.toMatchObject({
    code: "cancelled",
    outcome: "unknown",
  });
  expect(request).toHaveBeenCalledTimes(2);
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
  await expect(network.connectTls(address)).rejects.toThrow();
  await expect(socket.write(new Uint8Array([1]))).rejects.toThrow();
  await expect(socket.close()).rejects.toThrow();
  expect(request).toHaveBeenCalledTimes(2);
});
