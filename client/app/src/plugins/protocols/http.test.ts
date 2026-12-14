import { expect, test, vi } from "vitest";
import { create } from "./http";
import { protocolCall } from "./transport";

const url = "https://example.invalid/calendar/";
const headers = { etag: ["v1"], "x-test": ["a", "b"] };

test("passes DAV text and repeated headers through the protocol envelope", async () => {
  const response = { status: 207, headers, body: "<multistatus/>" };
  const send = vi.fn().mockResolvedValue(response);
  const { http } = create(protocolCall("http", send));
  const input = {
    url,
    method: "REPORT" as const,
    headers: { Depth: "1" },
    body: "<calendar-query/>",
  };
  expect(await http.request(input)).toEqual(response);
  expect(send).toHaveBeenCalledWith({
    operation: "protocol",
    protocol: "http",
    request: { action: "request", input },
  });
});

test("keeps binary request and response bytes out of JSON arrays", async () => {
  const call = vi
    .fn()
    .mockResolvedValue({ status: 409, headers, body: "/wA=" });
  const { http } = create(call);
  expect(
    await http.requestBytes({ url, method: "PUT", body: Uint8Array.of(1) }),
  ).toEqual({
    status: 409,
    headers,
    body: Uint8Array.of(255, 0),
  });
  expect(call).toHaveBeenCalledWith("requestBytes", {
    url,
    method: "PUT",
    body: "AQ==",
  });
});

test("uses native transfer ids, distinct EOF and explicit abort", async () => {
  const call = vi
    .fn()
    .mockResolvedValueOnce({ status: 200, headers, id: "download" })
    .mockResolvedValueOnce("/w==")
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce("upload")
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce({ status: 201, headers, body: "AQ==" })
    .mockResolvedValueOnce(null);
  const { http } = create(call);
  const { id } = await http.openDownload({ url, followSameOrigin: true });
  expect(await http.read(id)).toEqual(Uint8Array.of(255));
  expect(await http.read(id)).toBeNull();
  const upload = await http.openUpload({ url, method: "PUT", size: 2 });
  await http.write(upload, Uint8Array.of(0, 255));
  expect(await http.finish(upload)).toEqual({
    status: 201,
    headers,
    body: Uint8Array.of(1),
  });
  await http.abort("another");
  expect(call.mock.calls).toEqual([
    ["openDownload", { url, followSameOrigin: true }],
    ["read", { id: "download" }],
    ["read", { id: "download" }],
    ["openUpload", { url, method: "PUT", size: 2 }],
    ["write", { id: "upload", chunk: "AP8=" }],
    ["finish", { id: "upload" }],
    ["abort", { id: "another" }],
  ]);
});

test("streams in ordered 1 MiB blocks and waits before pulling more", async () => {
  let release!: () => void;
  const gate = new Promise<null>((resolve) => {
    release = () => resolve(null);
  });
  let started!: () => void;
  const first = new Promise<void>((resolve) => {
    started = resolve;
  });
  const call = vi
    .fn()
    .mockResolvedValueOnce("stream")
    .mockImplementationOnce(() => {
      started();
      return gate;
    })
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce({ status: 201, headers, body: "AQ==" });
  const { http } = create(call);
  let done = false;
  async function* source() {
    const bytes = new Uint8Array(1024 * 1024 + 1);
    bytes[bytes.length - 1] = 255;
    yield bytes;
    done = true;
  }
  const input = { url, method: "POST" as const };
  const result = http.streamUpload(input, source());
  await first;
  expect(done).toBe(false);
  expect(call).toHaveBeenCalledTimes(2);
  release();
  expect(await result).toEqual({
    status: 201,
    headers,
    body: Uint8Array.of(1),
  });
  expect(call.mock.calls).toEqual([
    ["openStream", input],
    ["writeStream", { id: "stream", chunk: btoa("\0".repeat(1024 * 1024)) }],
    ["writeStream", { id: "stream", chunk: "/w==" }],
    ["finishStream", { id: "stream" }],
  ]);
});

test("returns early HTTP rejections without requesting more bytes or finishing", async () => {
  const call = vi
    .fn()
    .mockResolvedValueOnce("s")
    .mockResolvedValueOnce({ status: 413, headers, body: "AA==" });
  async function* source() {
    yield Uint8Array.of(1);
    throw new Error("pulled after rejection");
  }
  expect(
    await create(call).http.streamUpload({ url, method: "PUT" }, source()),
  ).toEqual({ status: 413, headers, body: Uint8Array.of(0) });
  expect(call).toHaveBeenCalledTimes(2);
});

test("empty blocks cannot keep a stalled upload alive", async () => {
  const call = vi.fn().mockResolvedValueOnce("s").mockResolvedValueOnce(null);
  async function* source() {
    yield new Uint8Array();
    throw new Error("unexpected second pull");
  }
  await expect(
    create(call).http.streamUpload({ url, method: "PUT" }, source()),
  ).rejects.toThrow("ipc_invalid_arguments");
  expect(call).toHaveBeenLastCalledWith("abort", { id: "s" });
});

test("aborts an interrupted source without finishing or replaying it", async () => {
  const call = vi
    .fn()
    .mockResolvedValueOnce("s")
    .mockResolvedValueOnce(null)
    .mockRejectedValueOnce(new Error("closed"));
  async function* source() {
    yield Uint8Array.of(1);
    throw new Error("interrupted");
  }
  const input = { url, method: "PATCH" as const };
  await expect(create(call).http.streamUpload(input, source())).rejects.toThrow(
    "interrupted",
  );
  expect(call.mock.calls).toEqual([
    ["openStream", input],
    ["writeStream", { id: "s", chunk: "AQ==" }],
    ["abort", { id: "s" }],
  ]);
});

test("aborts a stalled source without waiting for generator cleanup or sending late bytes", async () => {
  vi.useFakeTimers();
  try {
    const call = vi
      .fn()
      .mockResolvedValueOnce("s")
      .mockResolvedValueOnce(null)
      .mockRejectedValueOnce(new Error("already closed"));
    let release!: () => void;
    const blocked = new Promise<void>((resolve) => {
      release = resolve;
    });
    const closed = vi.fn();
    async function* source() {
      try {
        yield Uint8Array.of(1);
        await blocked;
        yield Uint8Array.of(2);
      } finally {
        closed();
      }
    }
    const input = { url, method: "PUT" as const };
    const result = create(call).http.streamUpload(input, source());
    const rejected = expect(result).rejects.toThrow(
      "native.plugins.httpUncertain",
    );
    await vi.advanceTimersByTimeAsync(29_999);
    expect(call).toHaveBeenCalledTimes(2);
    expect(vi.getTimerCount()).toBe(1);
    await vi.advanceTimersByTimeAsync(1);
    await rejected;
    expect(closed).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
    release();
    await vi.advanceTimersByTimeAsync(0);
    expect(closed).toHaveBeenCalledOnce();
    expect(call.mock.calls).toEqual([
      ["openStream", input],
      ["writeStream", { id: "s", chunk: "AQ==" }],
      ["abort", { id: "s" }],
    ]);
  } finally {
    vi.useRealTimers();
  }
});

test("resets the source deadline per pull and clears timers after completion", async () => {
  vi.useFakeTimers();
  try {
    const call = vi.fn().mockImplementation(async (action: string) => {
      if (action === "openStream") return "s";
      if (action === "finishStream") return { status: 201, headers, body: "" };
      return null;
    });
    async function* source() {
      for (let i = 0; i < 4; i++) {
        await new Promise<void>((resolve) => {
          setTimeout(resolve, 20_000);
        });
        yield Uint8Array.of(i);
      }
    }
    const result = create(call).http.streamUpload(
      { url, method: "PUT" },
      source(),
    );
    await vi.advanceTimersByTimeAsync(80_000);
    expect((await result).status).toBe(201);
    expect(vi.getTimerCount()).toBe(0);
    expect(call).toHaveBeenCalledTimes(6);
  } finally {
    vi.useRealTimers();
  }
});

test("rejects invalid byte inputs locally and malformed replies without retry", async () => {
  const call = vi.fn().mockResolvedValue("AB==");
  const { http } = create(call);
  await expect(
    http.write("id", new Uint8Array(1024 * 1024 + 1)),
  ).rejects.toThrow("native.plugins.networkLimit");
  await expect(
    http.requestBytes({ url, body: [1] as unknown as Uint8Array }),
  ).rejects.toThrow("ipc_invalid_arguments");
  expect(call).not.toHaveBeenCalled();
  await expect(http.read("id")).rejects.toThrow("native.plugins.networkFailed");
  expect(call).toHaveBeenCalledTimes(1);
});
