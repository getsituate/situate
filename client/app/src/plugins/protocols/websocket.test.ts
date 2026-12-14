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
  expect(Object.keys(socket).sort()).toEqual(["close", "receive", "send"]);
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
