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
