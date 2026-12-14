import { expect, it, vi } from "vitest";
import { create, type ImapConnection } from "./imap";
import { protocolCall } from "./transport";

const connection: ImapConnection = {
  host: "mail.example.test",
  port: 993,
  security: "tls",
  username: "reader",
  credential: "inbox-token",
  auth: "xoauth2",
};
const message = { mailbox: "INBOX", uidValidity: 7, uid: 42 };

it("passes the credential key and complete message identity and decodes raw MIME bytes", async () => {
  const request = vi.fn().mockResolvedValue({ dataBase64: "/w0KeA==" });
  const { imap } = create(protocolCall("imap", request));
  const options = { ...connection, password: "discard" };
  await expect(imap.fetchRaw(options, message)).resolves.toEqual(
    new Uint8Array([255, 13, 10, 120]),
  );
  expect(request).toHaveBeenCalledExactlyOnceWith({
    operation: "protocol",
    protocol: "imap",
    request: { action: "fetchRaw", input: { connection, message } },
  });
});

it("propagates identity changes without retrying", async () => {
  const request = vi
    .fn()
    .mockRejectedValue(new Error("native.plugins.imapIdentityChanged"));
  const { imap } = create(protocolCall("imap", request));
  await expect(imap.fetchMetadata(connection, message)).rejects.toThrow(
    "native.plugins.imapIdentityChanged",
  );
  expect(request).toHaveBeenCalledTimes(1);
});

it("pulls raw blocks only on demand and closes on early return", async () => {
  const request = vi
    .fn()
    .mockResolvedValueOnce({ id: "first", value: "/w0K" })
    .mockResolvedValueOnce({ id: "second", value: "eA==" })
    .mockResolvedValueOnce(null);
  const { imap } = create(protocolCall("imap", request));
  const options = { ...connection, password: "discard" };
  const stream = imap.streamRaw(options, message);
  expect(request).not.toHaveBeenCalled();
  const bytes: number[] = [];
  for await (const chunk of stream) {
    bytes.push(...chunk);
    if (bytes.length === 4) break;
    expect(request).toHaveBeenCalledExactlyOnceWith({
      operation: "protocol",
      protocol: "imap",
      request: { action: "streamRaw", input: { connection, message } },
    });
  }
  expect(bytes).toEqual([255, 13, 10, 120]);
  expect(request.mock.calls.slice(1).map(([call]) => call.request)).toEqual([
    { action: "next", input: { id: "first" } },
    { action: "close", input: { id: "second" } },
  ]);
});

it("does not turn a completed early return into an expired-cursor failure", async () => {
  const request = vi
    .fn()
    .mockResolvedValueOnce({ id: "old", value: "YQ==" })
    .mockRejectedValueOnce(new Error("native.plugins.imapFailed"));
  const { imap } = create(protocolCall("imap", request));
  const cursor = imap.streamRaw(connection, message)[Symbol.asyncIterator]();
  expect(await cursor.next()).toEqual({
    value: Uint8Array.of(97),
    done: false,
  });
  await expect(cursor.return!()).resolves.toMatchObject({ done: true });
  expect(request).toHaveBeenCalledTimes(2);
});

it("does not retry or report success after a failed partial fetch", async () => {
  const request = vi
    .fn()
    .mockResolvedValueOnce({ id: "first", value: "YQ==" })
    .mockRejectedValueOnce(new Error("native.plugins.imapIdentityChanged"));
  const { imap } = create(protocolCall("imap", request));
  const stream = imap.streamRaw(connection, message)[Symbol.asyncIterator]();
  await expect(stream.next()).resolves.toEqual({
    done: false,
    value: new Uint8Array([97]),
  });
  await expect(stream.next()).rejects.toThrow(
    "native.plugins.imapIdentityChanged",
  );
  await expect(stream.next()).resolves.toMatchObject({ done: true });
  expect(request).toHaveBeenCalledTimes(2);
});

it("iterates past empty search windows and releases the final page", async () => {
  const request = vi
    .fn()
    .mockResolvedValueOnce({
      id: "cursor",
      value: { uidValidity: 7, uids: [] },
    })
    .mockResolvedValueOnce({ id: null, value: { uidValidity: 7, uids: [42] } });
  const { imap } = create(protocolCall("imap", request));
  const query = { mailbox: "INBOX", unseen: true };
  const pages = [];
  for await (const page of imap.searchPages(connection, query))
    pages.push(page);
  expect(pages).toEqual([
    { uidValidity: 7, uids: [] },
    { uidValidity: 7, uids: [42] },
  ]);
  expect(request.mock.calls.map(([call]) => call.request)).toEqual([
    { action: "searchPages", input: { connection, query } },
    { action: "next", input: { id: "cursor" } },
  ]);
});
