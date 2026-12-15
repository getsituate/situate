import { expect, test, vi } from "vitest";
import { create } from "./http";
import { protocolCall, type ProtocolCall } from "./transport";

const url = "https://example.invalid/calendar/";
const headers = { etag: ["v1"], "x-test": ["a", "b"] };

const reply = { status: 201, headers, id: "response" };
const auth = { type: "oauth" as const, connection: "calendar" };
const limit = 1024 * 1024;

test("sends UTF-8 DAV text with an OAuth connection and preserves repeated headers", async () => {
  const send = vi
    .fn()
    .mockResolvedValueOnce({ ...reply, status: 207 })
    .mockResolvedValueOnce("IsM=")
    .mockResolvedValueOnce("qSI=")
    .mockResolvedValueOnce(null);
  const { http } = create(protocolCall("http", send));
  const result = await http.request({
    url,
    method: "REPORT",
    headers: { Depth: "1" },
    body: "é",
    auth,
  });
  expect(result).toMatchObject({ status: 207, ok: true, headers });
  expect(result).not.toHaveProperty("id");
  expect(send).toHaveBeenCalledExactlyOnceWith({
    operation: "protocol",
    protocol: "http",
    request: {
      action: "openDownload",
      input: {
        url,
        method: "REPORT",
        headers: { Depth: "1" },
        bodyBase64: "w6k=",
        auth,
      },
    },
  });
  expect(await result.json()).toBe("é");
  await result.close();
  await expect(result.text()).rejects.toThrow();
  expect(send).toHaveBeenCalledTimes(4);
});

test("keeps binary bodies out of JSON arrays and distinguishes absent from empty bodies", async () => {
  const call = vi
    .fn()
    .mockResolvedValueOnce(reply)
    .mockResolvedValueOnce("/wA=")
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce(reply);
  const { http } = create(call);
  const result = await http.request({
    url,
    method: "PUT",
    body: Uint8Array.of(1),
  });
  expect(await result.bytes()).toEqual(Uint8Array.of(255, 0));
  await http.request({ url, method: "POST", body: "" });
  expect(call.mock.calls).toEqual([
    ["openDownload", { url, method: "PUT", bodyBase64: "AQ==" }],
    ["read", { id: "response" }],
    ["read", { id: "response" }],
    ["openDownload", { url, method: "POST", bodyBase64: "" }],
  ]);
});

test("breaking iteration releases a single-use body exactly once", async () => {
  const call = vi
    .fn()
    .mockResolvedValueOnce(reply)
    .mockResolvedValueOnce("/w==")
    .mockResolvedValueOnce(null);
  const result = await create(call).http.request({
    url,
    followSameOrigin: true,
  });
  for await (const chunk of result.body) {
    expect(chunk).toEqual(Uint8Array.of(255));
    await expect(result.bytes()).rejects.toThrow();
    if (chunk.length > 0) break;
  }
  await result.close();
  expect(call.mock.calls).toEqual([
    ["openDownload", { url, followSameOrigin: true }],
    ["read", { id: "response" }],
    ["abort", { id: "response" }],
  ]);
});

test("close interrupts a pending read and discards late bytes", async () => {
  let release!: (chunk: string) => void;
  const pending = new Promise<string>((resolve) => {
    release = resolve;
  });
  const call = vi
    .fn()
    .mockResolvedValueOnce(reply)
    .mockReturnValueOnce(pending)
    .mockResolvedValueOnce(null);
  const result = await create(call).http.request({ url });
  const read = result.text();
  expect(call).toHaveBeenLastCalledWith("read", { id: "response" });
  await Promise.all([result.close(), result.close()]);
  release("AQ==");
  await expect(read).rejects.toThrow("native.plugins.hostCancelled");
  expect(call.mock.calls).toEqual([
    ["openDownload", { url }],
    ["read", { id: "response" }],
    ["abort", { id: "response" }],
  ]);
});

test("streams past the materialization limit but aborts oversized buffered reads", async () => {
  const chunk = btoa("x".repeat(limit));
  const call = vi
    .fn()
    .mockResolvedValueOnce(reply)
    .mockResolvedValueOnce(chunk)
    .mockResolvedValueOnce("YQ==")
    .mockResolvedValueOnce(null);
  const { http } = create(call);
  let length = 0;
  for await (const bytes of (await http.request({ url })).body)
    length += bytes.length;
  expect(length).toBe(limit + 1);
  call
    .mockResolvedValueOnce(reply)
    .mockResolvedValueOnce(chunk)
    .mockResolvedValueOnce("YQ==")
    .mockResolvedValueOnce(null);
  await expect((await http.request({ url })).text()).rejects.toThrow(
    "native.plugins.networkLimit",
  );
  expect(call).toHaveBeenLastCalledWith("abort", { id: "response" });
});

test("rejects malformed chunks without retry and preserves the error if cleanup fails", async () => {
  const call = vi
    .fn()
    .mockResolvedValueOnce(reply)
    .mockResolvedValueOnce("AB==")
    .mockRejectedValueOnce(new Error("closed"));
  await expect(
    (await create(call).http.request({ url })).bytes(),
  ).rejects.toThrow("native.plugins.networkFailed");
  expect(call.mock.calls.map(([action]) => action)).toEqual([
    "openDownload",
    "read",
    "abort",
  ]);
});

test.each(["PUT", "REPORT", "PROPFIND"])(
  "stages a large %s body without a size field and reads the response",
  async (method) => {
    const call = vi
      .fn()
      .mockResolvedValueOnce("u")
      .mockResolvedValueOnce(null)
      .mockResolvedValueOnce(null)
      .mockResolvedValueOnce(reply)
      .mockResolvedValueOnce("b2s=")
      .mockResolvedValueOnce(null);
    const result = await create(call).http.request({
      url,
      method,
      uploadMode: "staged",
      auth,
      body: new Uint8Array(limit + 1),
    });
    expect(await result.text()).toBe("ok");
    expect(call.mock.calls).toEqual([
      ["openUpload", { url, method, auth }],
      ["write", { id: "u", chunk: btoa("\0".repeat(limit)) }],
      ["write", { id: "u", chunk: "AA==" }],
      ["finish", { id: "u" }],
      ["read", { id: "response" }],
      ["read", { id: "response" }],
    ]);
  },
);

test.each(["REPORT", "PROPFIND", "SEARCH", "X-Sync.v2"])(
  "streams %s with the original method, headers and idle deadline",
  async (method) => {
    const call = vi
      .fn()
      .mockResolvedValueOnce("u")
      .mockResolvedValueOnce(null)
      .mockResolvedValueOnce({ ...reply, status: 207 })
      .mockResolvedValueOnce(null);
    async function* xml() {
      yield new TextEncoder().encode("<doc/>");
    }
    const input = {
      url,
      method,
      headers: { Depth: "1", "Content-Type": "application/xml" },
      idleTimeoutMs: 120_000,
    };
    const result = await create(call).http.request({ ...input, body: xml() });
    expect(result.status).toBe(207);
    await result.close();
    expect(call.mock.calls).toEqual([
      ["openStream", input],
      ["writeStream", { id: "u", chunk: "PGRvYy8+" }],
      ["finishStream", { id: "u" }],
      ["abort", { id: "response" }],
    ]);
  },
);

test("rejects malformed or blocked methods and invalid deadlines before pulling data", async () => {
  const call = vi.fn();
  const { http } = create(call);
  const next = vi.fn();
  const body = { [Symbol.asyncIterator]: () => ({ next }) };
  for (const method of [
    "",
    "cOnNeCt",
    "trace",
    "TRACK",
    "Pri",
    "A B",
    "A/B",
    "A\n",
    "head",
  ]) {
    await expect(http.request({ url, method, body })).rejects.toThrow(
      "ipc_invalid_arguments",
    );
  }
  for (const idleTimeoutMs of [0, -1, 0.1, 3_600_001, Infinity, NaN]) {
    await expect(http.request({ url, idleTimeoutMs })).rejects.toThrow(
      "ipc_invalid_arguments",
    );
  }
  expect(next).not.toHaveBeenCalled();
  expect(call).not.toHaveBeenCalled();
});

test("invalid sources, empty chunks, redirects and HEAD uploads fail before sending", async () => {
  const call = vi.fn();
  const { http } = create(call);
  async function* emptyChunk() {
    yield new Uint8Array();
  }
  for (const body of [null, [1], {}, emptyChunk()]) {
    await expect(
      http.request({ url, method: "PUT", body: body as Uint8Array }),
    ).rejects.toThrow("ipc_invalid_arguments");
  }
  await expect(http.request({ url, body: "x" })).rejects.toThrow(
    "ipc_invalid_arguments",
  );
  await expect(
    http.request({ url, method: "HEAD", body: new Uint8Array(limit + 1) }),
  ).rejects.toThrow("ipc_invalid_arguments");
  await expect(
    http.request({
      url,
      method: "POST",
      followSameOrigin: true,
      body: emptyChunk(),
    }),
  ).rejects.toThrow("ipc_invalid_arguments");
  expect(call).not.toHaveBeenCalled();
});

test("finishes an empty stream once and preserves a failed finish across cleanup", async () => {
  const call = vi
    .fn()
    .mockResolvedValueOnce("u")
    .mockRejectedValueOnce(new Error("interrupted"))
    .mockRejectedValueOnce(new Error("consumed"));
  const body = {
    [Symbol.asyncIterator]: () => ({
      next: async () => ({ done: true as const, value: undefined }),
    }),
  };
  await expect(
    create(call).http.request({ url, method: "POST", body }),
  ).rejects.toThrow("interrupted");
  expect(call.mock.calls).toEqual([
    ["openStream", { url, method: "POST" }],
    ["finishStream", { id: "u" }],
    ["abort", { id: "u" }],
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
    .mockResolvedValueOnce(reply);
  const { http } = create(call);
  let done = false;
  async function* source() {
    const bytes = new Uint8Array(1024 * 1024 + 1);
    bytes[bytes.length - 1] = 255;
    yield bytes;
    done = true;
  }
  const input = { url, method: "POST" as const };
  const result = http.request({ ...input, body: source() });
  await first;
  expect(done).toBe(false);
  expect(call).toHaveBeenCalledTimes(2);
  release();
  expect((await result).status).toBe(201);
  expect(call.mock.calls).toEqual([
    ["openStream", input],
    ["writeStream", { id: "stream", chunk: btoa("\0".repeat(1024 * 1024)) }],
    ["writeStream", { id: "stream", chunk: "/w==" }],
    ["finishStream", { id: "stream" }],
  ]);
});

test.each(["direct", "staged"] as const)(
  "returns early %s rejections and closes the source without pulling more",
  async (uploadMode) => {
    const call = vi
      .fn()
      .mockResolvedValueOnce("s")
      .mockResolvedValueOnce({ ...reply, status: 413 })
      .mockResolvedValueOnce("AA==")
      .mockResolvedValueOnce(null);
    const closed = vi.fn();
    async function* source() {
      try {
        yield Uint8Array.of(1);
        throw new Error("pulled after rejection");
      } finally {
        closed();
      }
    }
    const response = await create(call).http.request({
      url,
      method: "PUT",
      uploadMode,
      body: source(),
    });
    expect(response.ok).toBe(false);
    expect(response.status).toBe(413);
    expect(await response.bytes()).toEqual(Uint8Array.of(0));
    expect(closed).toHaveBeenCalledOnce();
    expect(call.mock.calls.map(([action]) => action)).toEqual([
      uploadMode === "direct" ? "openStream" : "openUpload",
      uploadMode === "direct" ? "writeStream" : "write",
      "read",
      "read",
    ]);
  },
);

test("closes an upstream response on an early rejection without aborting the new response", async () => {
  const call = vi
    .fn()
    .mockResolvedValueOnce({ ...reply, id: "source" })
    .mockResolvedValueOnce("AQ==")
    .mockResolvedValueOnce("sink")
    .mockResolvedValueOnce({ ...reply, status: 413 })
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce("bm8=")
    .mockResolvedValueOnce(null);
  const { http } = create(call);
  const { body } = await http.request({ url });
  const result = await http.request({ url, method: "POST", body });
  expect(call).toHaveBeenLastCalledWith("abort", { id: "source" });
  expect(await result.text()).toBe("no");
  expect(call).toHaveBeenCalledTimes(7);
});

test("aborts an interrupted source without finishing or replaying it", async () => {
  const call = vi
    .fn()
    .mockResolvedValueOnce("s")
    .mockResolvedValueOnce(null)
    .mockRejectedValueOnce(
      Object.assign(new Error("native.plugins.httpUncertain"), {
        outcome: "unknown",
      }),
    );
  async function* source() {
    yield Uint8Array.of(1);
    throw new Error("interrupted");
  }
  const input = { url, method: "PATCH" as const };
  await expect(
    create(call).http.request({ ...input, body: source() }),
  ).rejects.toMatchObject({ outcome: "unknown" });
  expect(call.mock.calls).toEqual([
    ["openStream", input],
    ["writeStream", { id: "s", chunk: "AQ==" }],
    ["abort", { id: "s" }],
  ]);
});

test("preserves an early rejection when a producer never finishes cleanup", async () => {
  vi.useFakeTimers();
  try {
    const call = vi
      .fn()
      .mockResolvedValueOnce("upload")
      .mockResolvedValueOnce({ ...reply, status: 413 })
      .mockResolvedValueOnce(null);
    const body = {
      [Symbol.asyncIterator]: () => ({
        next: async () => ({ done: false as const, value: Uint8Array.of(1) }),
        return: () => new Promise<never>(() => {}),
      }),
    };
    const pending = create(call).http.request({ url, method: "PUT", body });
    await vi.advanceTimersByTimeAsync(30_000);
    const response = await pending;
    expect(response.status).toBe(413);
    await response.close();
    expect(call.mock.calls.map(([action]) => action)).toEqual([
      "openStream",
      "writeStream",
      "abort",
    ]);
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    vi.useRealTimers();
  }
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
    const result = create(call).http.request({ ...input, body: source() });
    const rejected = expect(result).rejects.toMatchObject({
      code: "timeout",
      outcome: "none",
    });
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

test("requests cleanup on a stalled first pull without opening a transfer", async () => {
  vi.useFakeTimers();
  try {
    const call = vi.fn();
    const cleanup = vi.fn().mockResolvedValue({ done: true });
    const body = {
      [Symbol.asyncIterator]: () => ({
        next: () => new Promise<never>(() => {}),
        return: cleanup,
      }),
    };
    const request = create(call).http.request({ url, method: "PUT", body });
    const failure = expect(request).rejects.toMatchObject({
      code: "timeout",
      outcome: "none",
    });
    await vi.advanceTimersByTimeAsync(30_000);
    await failure;
    expect(cleanup).toHaveBeenCalledOnce();
    expect(call).not.toHaveBeenCalled();
  } finally {
    vi.useRealTimers();
  }
});

test("resets the source deadline per pull and clears timers after completion", async () => {
  vi.useFakeTimers();
  try {
    const call = vi.fn().mockImplementation(async (action: string) => {
      if (action === "openStream") return "s";
      if (action === "finishStream") return reply;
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
    const result = create(call).http.request({
      url,
      method: "PUT",
      body: source(),
    });
    await vi.advanceTimersByTimeAsync(80_000);
    expect((await result).status).toBe(201);
    expect(vi.getTimerCount()).toBe(0);
    expect(call).toHaveBeenCalledTimes(6);
  } finally {
    vi.useRealTimers();
  }
});

test("pipes a slow response without letting unrelated reads extend a stalled upload", async () => {
  vi.useFakeTimers();
  try {
    let reads = 0;
    const call = vi.fn(async (action: string) => {
      if (action === "openDownload") return { ...reply, id: "source" };
      if (action === "read") {
        if (++reads === 1) return "AQ==";
        if (reads > 2) return null;
        await new Promise((resolve) => {
          setTimeout(resolve, 64_000);
        });
        return "Ag==";
      }
      if (action === "openStream") return "upload";
      if (action === "finishStream") return reply;
      return null;
    });
    const { http } = create(call as ProtocolCall);
    const source = await http.request({ url });
    const result = http.request({ url, method: "PUT", body: source.body });
    const never = {
      [Symbol.asyncIterator]: () => ({
        next: () => new Promise<never>(() => {}),
      }),
    };
    const stalled = expect(
      http.request({ url, method: "PUT", body: never }),
    ).rejects.toMatchObject({ code: "timeout", outcome: "none" });
    await vi.advanceTimersByTimeAsync(30_000);
    await stalled;
    await vi.advanceTimersByTimeAsync(34_000);
    expect((await result).status).toBe(201);
    expect(
      call.mock.calls.filter(([action]) => action === "writeStream"),
    ).toHaveLength(2);
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    vi.useRealTimers();
  }
});
