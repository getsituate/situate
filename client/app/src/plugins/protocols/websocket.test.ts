import { expect, it, vi } from "vitest";
import { protocolCall } from "./transport";
import { create } from "./websocket";

function setup() {
  const request = vi.fn();
  const { websocket } = create(protocolCall("websocket", request));
  return { websocket, request };
}

it("preserves text, binary slices, and peer closure across protocol requests", async () => {
  const { websocket, request } = setup();
  const url = "wss://example.test/events";
  request.mockResolvedValueOnce(3);
  const socketId = await websocket.open(url);
  expect(socketId).toBe(3);
  await websocket.send(socketId, "hi");
  await websocket.send(socketId, new Uint8Array([99, 0, 255]).subarray(1));
  request
    .mockResolvedValueOnce({ text: "" })
    .mockResolvedValueOnce({ dataBase64: "AP8=" })
    .mockResolvedValueOnce(null);
  expect(await websocket.receive(socketId)).toBe("");
  expect(await websocket.receive(socketId)).toEqual(new Uint8Array([0, 255]));
  expect(await websocket.receive(socketId)).toBeNull();
  await websocket.close(socketId);
  expect(request.mock.calls.map(([value]) => value)).toEqual(
    [
      { action: "open", input: { url } },
      { action: "send", input: { socketId: 3, message: { text: "hi" } } },
      {
        action: "send",
        input: { socketId: 3, message: { dataBase64: "AP8=" } },
      },
      ...Array(3).fill({ action: "receive", input: { socketId: 3 } }),
      { action: "close", input: { socketId: 3 } },
    ].map((request) => ({
      operation: "protocol",
      protocol: "websocket",
      request,
    })),
  );
});

it("limits UTF-8 bytes and binary bytes before IPC and never retries a failed send", async () => {
  const { websocket, request } = setup();
  await expect(websocket.send(1, "é".repeat(32769))).rejects.toThrow(
    "native.plugins.networkLimit",
  );
  await expect(websocket.send(1, new Uint8Array(65537))).rejects.toThrow(
    "native.plugins.networkLimit",
  );
  expect(request).not.toHaveBeenCalled();
  request.mockRejectedValueOnce(new Error("native.plugins.networkFailed"));
  await expect(websocket.send(1, new Uint8Array(65536))).rejects.toThrow(
    "native.plugins.networkFailed",
  );
  expect(request).toHaveBeenCalledTimes(1);
});

it("keeps escaped text below the IPC envelope and preserves its leading BOM", async () => {
  const { websocket, request } = setup();
  request.mockResolvedValueOnce(1);
  const id = await websocket.open("wss://example.test/events", {
    maxMessageBytes: 1048576,
  });
  const text = "\ufeff" + "\0".repeat(1048573);
  await websocket.send(id, text);
  const sent = request.mock.calls[1][0];
  expect(JSON.stringify(sent).length).toBeLessThan(2 * 1024 * 1024);
  request.mockResolvedValueOnce(sent.request.input.message);
  expect(await websocket.receive(id)).toBe(text);
});

it("keeps configured limits separate and accepts 1 MiB binary messages", async () => {
  const { websocket, request } = setup();
  const url = "wss://example.test/events";
  request.mockResolvedValueOnce(1).mockResolvedValueOnce(2);
  const large = await websocket.open(url, { maxMessageBytes: 1048576 });
  const small = await websocket.open(url, { maxMessageBytes: 2 });
  expect(request.mock.calls[0][0].request).toEqual({
    action: "open",
    input: { url, maxMessageBytes: 1048576 },
  });
  await expect(websocket.send(small, "éa")).rejects.toThrow(
    "native.plugins.networkLimit",
  );
  await expect(websocket.send(large, new Uint8Array(1048577))).rejects.toThrow(
    "native.plugins.networkLimit",
  );
  expect(request).toHaveBeenCalledTimes(2);
  const bytes = new Uint8Array(1048576).fill(255);
  await websocket.send(large, bytes);
  const encoded = "/".repeat(1398101) + "w==";
  expect(request.mock.calls[2][0].request.input.message.dataBase64).toBe(
    encoded,
  );
  request
    .mockResolvedValueOnce({ text: "é" })
    .mockResolvedValueOnce({ dataBase64: encoded });
  expect(await websocket.receive(small)).toBe("é");
  const received = await websocket.receive(large);
  expect(received).toBeInstanceOf(Uint8Array);
  expect(received).toHaveLength(1048576);
  expect((received as Uint8Array).every((byte) => byte === 255)).toBe(true);
});

it.each([0, -1, 1.5, 1048577, NaN])(
  "rejects a message limit of %s before opening",
  async (maxMessageBytes) => {
    const { websocket, request } = setup();
    await expect(
      websocket.open("wss://example.test", { maxMessageBytes }),
    ).rejects.toThrow("native.plugins.networkLimit");
    expect(request).not.toHaveBeenCalled();
  },
);

it.each(["?", "AB==", "AA", "AA== "])(
  "rejects malformed or noncanonical bytes: %s",
  async (dataBase64) => {
    const { websocket, request } = setup();
    request.mockResolvedValueOnce({ dataBase64 });
    await expect(websocket.receive(1)).rejects.toThrow(
      "native.plugins.networkFailed",
    );
  },
);
