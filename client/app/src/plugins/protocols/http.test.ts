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
