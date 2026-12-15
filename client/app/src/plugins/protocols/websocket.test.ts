import { expect, it, vi } from "vitest";
import { protocolCall } from "./transport";
import { create } from "./websocket";

const url = "wss://example.test/events";

function setup() {
  const request = vi.fn().mockResolvedValue(null);
  const { websocket } = create(protocolCall("websocket", request));
  return { websocket, request };
}

it("preserves text, binary slices, and peer closure across protocol requests", async () => {
  const { websocket, request } = setup();
  request.mockResolvedValueOnce(3);
  const socket = await websocket.connect(url);
  expect(Object.keys(websocket)).toEqual(["connect"]);
  expect(Object.keys(socket).sort()).toEqual([
    "close",
    "peerClose",
    "ping",
    "pong",
    "protocol",
    "receive",
    "receiveEvent",
    "send",
  ]);
  expect(socket.protocol).toBeNull();
  expect(socket.peerClose).toBeNull();
  expect(Object.isFrozen(socket)).toBe(true);
  await socket.send("hi");
  await socket.send(new Uint8Array([99, 0, 255]).subarray(1));
  request
    .mockResolvedValueOnce({ text: "" })
    .mockResolvedValueOnce({ dataBase64: "AP8=" })
    .mockResolvedValueOnce(null);
  expect(await socket.receive()).toBe("");
  expect(await socket.receive()).toEqual(new Uint8Array([0, 255]));
  expect(await socket.receive()).toBeNull();
  await socket.close();
  await expect(socket.send("late")).rejects.toThrow();
  expect(request.mock.calls.map(([value]) => value)).toEqual(
    [
      { action: "open", input: { url } },
      { action: "send", input: { socketId: 3, message: { text: "hi" } } },
      {
        action: "send",
        input: { socketId: 3, message: { dataBase64: "AP8=" } },
      },
      ...Array(3).fill({ action: "receive", input: { socketId: 3 } }),
    ].map((request) => ({
      operation: "protocol",
      protocol: "websocket",
      request,
    })),
  );
});

it("limits UTF-8 bytes and binary bytes before IPC and never retries a failed send", async () => {
  const { websocket, request } = setup();
  request.mockResolvedValueOnce(1);
  const socket = await websocket.connect(url);
  await expect(socket.send("é".repeat(32769))).rejects.toThrow(
    "native.plugins.networkLimit",
  );
  await expect(socket.send(new Uint8Array(65537))).rejects.toThrow(
    "native.plugins.networkLimit",
  );
  expect(request).toHaveBeenCalledOnce();
  request.mockRejectedValueOnce(new Error("native.plugins.networkFailed"));
  await expect(socket.send(new Uint8Array(65536))).rejects.toThrow(
    "native.plugins.networkFailed",
  );
  expect(request).toHaveBeenCalledTimes(2);
});

it("keeps escaped text below the IPC envelope and preserves its leading BOM", async () => {
  const { websocket, request } = setup();
  request.mockResolvedValueOnce(1);
  const socket = await websocket.connect(url, {
    maxMessageBytes: 1048576,
  });
  const text = "\ufeff" + "\0".repeat(1048573);
  await socket.send(text);
  const sent = request.mock.calls[1][0];
  expect(JSON.stringify(sent).length).toBeLessThan(2 * 1024 * 1024);
  request.mockResolvedValueOnce(sent.request.input.message);
  expect(await socket.receive()).toBe(text);
});

it("keeps configured limits separate and accepts 1 MiB binary messages", async () => {
  const { websocket, request } = setup();
  request.mockResolvedValueOnce(1).mockResolvedValueOnce(2);
  const large = await websocket.connect(url, { maxMessageBytes: 1048576 });
  const small = await websocket.connect(url, { maxMessageBytes: 2 });
  expect(request.mock.calls[0][0].request).toEqual({
    action: "open",
    input: { url, maxMessageBytes: 1048576 },
  });
  await expect(small.send("éa")).rejects.toThrow("native.plugins.networkLimit");
  await expect(large.send(new Uint8Array(1048577))).rejects.toThrow(
    "native.plugins.networkLimit",
  );
  expect(request).toHaveBeenCalledTimes(2);
  const bytes = new Uint8Array(1048576).fill(255);
  await large.send(bytes);
  const encoded = "/".repeat(1398101) + "w==";
  expect(request.mock.calls[2][0].request.input.message.dataBase64).toBe(
    encoded,
  );
  request
    .mockResolvedValueOnce({ text: "é" })
    .mockResolvedValueOnce({ dataBase64: encoded });
  expect(await small.receive()).toBe("é");
  const received = await large.receive();
  expect(received).toBeInstanceOf(Uint8Array);
  expect(received).toHaveLength(1048576);
  expect((received as Uint8Array).every((byte) => byte === 255)).toBe(true);
});

it("pulls messages on demand and closes once on break", async () => {
  const { websocket, request } = setup();
  request
    .mockResolvedValueOnce(7)
    .mockResolvedValueOnce({ text: "hi" })
    .mockResolvedValueOnce({ dataBase64: "AP8=" });
  const socket = await websocket.connect(url);
  const messages = [];
  for await (const message of socket) {
    messages.push(message);
    if (messages.length === 2) break;
  }
  expect(messages).toEqual(["hi", new Uint8Array([0, 255])]);
  expect(request.mock.calls[3][0].request).toEqual({
    action: "close",
    input: { socketId: 7 },
  });
  await socket.close();
  await expect(socket.receive()).rejects.toThrow();
  expect(request).toHaveBeenCalledTimes(4);
});

it("ends iteration on peer closure without reading again", async () => {
  const { websocket, request } = setup();
  request.mockResolvedValueOnce(1).mockResolvedValueOnce(null);
  const socket = await websocket.connect(url);
  expect(await socket[Symbol.asyncIterator]().next()).toEqual({
    done: true,
    value: undefined,
  });
  expect(request).toHaveBeenCalledTimes(2);
});

it("preserves an interrupted receive when iterator cleanup also fails", async () => {
  const { websocket, request } = setup();
  const interrupted = new Error("cancelled");
  request
    .mockResolvedValueOnce(1)
    .mockRejectedValueOnce(interrupted)
    .mockRejectedValueOnce(new Error("closed"));
  const socket = await websocket.connect(url);
  await expect(socket[Symbol.asyncIterator]().next()).rejects.toBe(interrupted);
  await expect(socket.close()).rejects.toThrow("closed");
  expect(request).toHaveBeenCalledTimes(3);
});

it("shares a failed close and rejects further writes without dispatch", async () => {
  const { websocket, request } = setup();
  request
    .mockResolvedValueOnce(1)
    .mockRejectedValueOnce(new Error("uncertain"));
  const socket = await websocket.connect(url);
  const first = socket.close();
  const second = socket.close();
  await expect(first).rejects.toThrow("uncertain");
  await expect(second).rejects.toThrow("uncertain");
  await expect(socket.send("late")).rejects.toThrow();
  expect(request).toHaveBeenCalledTimes(2);
});

it.each([0, -1, 1.5, 1048577, NaN])(
  "rejects a message limit of %s before opening",
  async (maxMessageBytes) => {
    const { websocket, request } = setup();
    await expect(websocket.connect(url, { maxMessageBytes })).rejects.toThrow(
      "native.plugins.networkLimit",
    );
    expect(request).not.toHaveBeenCalled();
  },
);

it.each(["?", "AB==", "AA", "AA== "])(
  "rejects malformed or noncanonical bytes: %s",
  async (dataBase64) => {
    const { websocket, request } = setup();
    request.mockResolvedValueOnce(1).mockResolvedValueOnce({ dataBase64 });
    const socket = await websocket.connect(url);
    await expect(socket.receive()).rejects.toThrow(
      "native.plugins.networkFailed",
    );
  },
);

it("offers subprotocols and refers to a native OAuth connection by name", async () => {
  const { websocket, request } = setup();
  const options = {
    protocols: ["chat", "chat.v2"],
    auth: { type: "oauth" as const, connection: "chat-account" },
    headers: { "X-Room": "green" },
    connectTimeoutMs: 12000,
    idleTimeoutMs: 180000,
  };
  request.mockResolvedValueOnce({ socketId: 4, protocol: "chat.v2" });
  const socket = await websocket.connect(url, options);
  expect(socket.protocol).toBe("chat.v2");
  expect(request.mock.calls[0][0].request).toEqual({
    action: "open",
    input: { url, ...options },
  });
  request.mockResolvedValueOnce({ socketId: 5, protocol: "other" });
  await expect(websocket.connect(url, options)).rejects.toThrow(
    "native.plugins.networkFailed",
  );
});

it("allows writes during a long wait and preserves peer close details", async () => {
  const { websocket, request } = setup();
  let finish!: (value: unknown) => void;
  const pending = new Promise((resolve) => {
    finish = resolve;
  });
  request.mockResolvedValueOnce(2).mockReturnValueOnce(pending);
  const socket = await websocket.connect(url);
  const read = socket.receive(120000);
  await expect(socket.receiveEvent()).rejects.toThrow(
    "native.plugins.networkFailed",
  );
  await socket.send("hello");
  await socket.ping(new Uint8Array([0, 255]));
  await socket.pong();
  expect(request.mock.calls.slice(1).map(([v]) => v.request)).toEqual([
    { action: "receive", input: { socketId: 2, timeoutMs: 120000 } },
    { action: "send", input: { socketId: 2, message: { text: "hello" } } },
    { action: "send", input: { socketId: 2, message: { pingBase64: "AP8=" } } },
    { action: "send", input: { socketId: 2, message: { pongBase64: "" } } },
  ]);
  finish({ close: { code: 4001, reason: "done" } });
  expect(await read).toBeNull();
  expect(socket.peerClose).toEqual({ code: 4001, reason: "done" });
  await socket.close();
  await expect(socket.ping()).rejects.toThrow("native.plugins.networkFailed");
  expect(request).toHaveBeenCalledTimes(5);
});

it("reports control events and application messages through receive", async () => {
  const { websocket, request } = setup();
  request
    .mockResolvedValueOnce(2)
    .mockResolvedValueOnce({ pingBase64: "Kg==" })
    .mockResolvedValueOnce({ pongBase64: "" })
    .mockResolvedValueOnce({ text: "hi" })
    .mockResolvedValueOnce(null);
  const socket = await websocket.connect(url);
  expect(await socket.receiveEvent(5000)).toEqual({
    type: "ping",
    data: new Uint8Array([42]),
  });
  expect(request.mock.calls[1][0].request).toEqual({
    action: "receive",
    input: { socketId: 2, timeoutMs: 5000, controls: true },
  });
  expect(await socket.receiveEvent()).toEqual({
    type: "pong",
    data: new Uint8Array(),
  });
  expect(await socket.receiveEvent()).toEqual({ type: "message", data: "hi" });
  expect(await socket.receiveEvent()).toEqual({
    type: "close",
    code: null,
    reason: "",
  });
});

it("closes during an interrupted read without retrying an uncertain control write", async () => {
  const { websocket, request } = setup();
  let interrupt!: (reason: Error) => void;
  const pending = new Promise((_, reject) => {
    interrupt = reject;
  });
  request
    .mockResolvedValueOnce(7)
    .mockReturnValueOnce(pending)
    .mockRejectedValueOnce(new Error("uncertain"));
  const socket = await websocket.connect(url);
  const read = socket.receiveEvent();
  await expect(socket.ping()).rejects.toThrow("uncertain");
  await socket.close(4000, "end");
  interrupt(new Error("cancelled"));
  await expect(read).rejects.toThrow("cancelled");
  expect(request.mock.calls[3][0].request).toEqual({
    action: "close",
    input: { socketId: 7, code: 4000, reason: "end" },
  });
  await socket.close();
  expect(request).toHaveBeenCalledTimes(4);
});

it("bounds timeouts and control payloads without consuming the socket", async () => {
  const { websocket, request } = setup();
  await expect(websocket.connect(url, { connectTimeoutMs: 0 })).rejects.toThrow(
    "native.plugins.networkLimit",
  );
  await expect(
    websocket.connect(url, { idleTimeoutMs: 86400001 }),
  ).rejects.toThrow("native.plugins.networkLimit");
  request.mockResolvedValueOnce(1);
  const socket = await websocket.connect(url, { maxMessageBytes: 1 });
  await expect(socket.receive(1.5)).rejects.toThrow(
    "native.plugins.networkLimit",
  );
  await expect(socket.ping(new Uint8Array(126))).rejects.toThrow(
    "native.plugins.networkLimit",
  );
  await expect(socket.close(1006)).rejects.toThrow();
  await expect(socket.close(1000, "é".repeat(62))).rejects.toThrow(
    "native.plugins.networkLimit",
  );
  expect(request).toHaveBeenCalledOnce();
  await socket.pong(new Uint8Array(125));
  await socket.close(1000, "é".repeat(61) + "!");
  expect(request).toHaveBeenCalledTimes(3);
});
