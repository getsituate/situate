import { expect, it, vi } from "vitest";
import { create, type ImapConnection, type ImapMessage } from "./imap";
import { protocolCall } from "./transport";
import { create as createMail } from "./outbox";

const connection: ImapConnection = {
  host: "mail.example.test",
  port: 993,
  security: "tls",
  username: "reader",
  credential: "inbox-token",
  auth: "xoauth2",
};
const message = { mailbox: "INBOX", uidValidity: 7, uid: 42 };
const id = "session";

it("awaits cursor release before reusing a session after a bounded parse fails", async () => {
  const { session, request } = await open();
  const page = { id: "cursor", value: btoa("a".repeat(512 * 1024)) };
  let release!: () => void;
  const gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  request
    .mockResolvedValueOnce(page)
    .mockResolvedValueOnce(page)
    .mockResolvedValueOnce(page)
    .mockReturnValueOnce(gate)
    .mockResolvedValueOnce([]);
  const { mime } = createMail(protocolCall("outbox", request));
  let settled = false;
  const result = mime.parse(session.fetchRaw(message)).catch((error) => {
    settled = true;
    return error;
  });
  await vi.waitFor(() =>
    expect(request).toHaveBeenLastCalledWith(
      expect.objectContaining({
        request: { action: "release", input: { id: "cursor" } },
      }),
    ),
  );
  expect(settled).toBe(false);
  release();
  expect(await result).toMatchObject({ code: "limit", outcome: "none" });
  expect(await session.listMailboxes()).toEqual([]);
});

async function open() {
  const request = vi.fn().mockResolvedValueOnce({ id });
  const { imap } = create(protocolCall("imap", request));
  const options = { ...connection, password: "discard" };
  const session = await imap.connect(options);
  expect(request).toHaveBeenCalledExactlyOnceWith({
    operation: "protocol",
    protocol: "imap",
    request: { action: "connect", input: { connection } },
  });
  return {
    session,
    request,
    calls: () => request.mock.calls.slice(1).map(([call]) => call.request),
  };
}

it("uses one authenticated session for a paged search with nested reads", async () => {
  const { session, request, calls } = await open();
  const query = {
    mailbox: "INBOX",
    unseen: true,
    from: "sender",
    subject: "test",
  };
  request
    .mockResolvedValueOnce({ id: "empty", value: { uidValidity: 7, uids: [] } })
    .mockResolvedValueOnce({
      id: "more",
      value: { uidValidity: 7, uids: [42] },
    })
    .mockResolvedValueOnce({ size: 4 })
    .mockResolvedValueOnce({ id: "block", value: "/w0K" })
    .mockResolvedValueOnce({ id: null, value: "eA==" })
    .mockResolvedValueOnce({
      id: null,
      value: { uidValidity: 7, uids: [2, 1] },
    })
    .mockResolvedValueOnce(null);
  const matches: ImapMessage[] = [];
  const bytes: number[] = [];
  const results = session.search(query);
  expect(calls()).toEqual([]);
  for await (const match of results) {
    matches.push(match);
    if (match.uid !== 42) continue;
    await expect(session.fetchMetadata(match)).resolves.toEqual({ size: 4 });
    for await (const block of session.fetchRaw(match)) bytes.push(...block);
  }
  await session.close();
  expect(matches).toEqual([
    message,
    { ...message, uid: 2 },
    { ...message, uid: 1 },
  ]);
  expect(bytes).toEqual([255, 13, 10, 120]);
  expect(calls()).toEqual([
    { action: "search", input: { id, query } },
    { action: "next", input: { id: "empty" } },
    { action: "fetchMetadata", input: { id, message } },
    { action: "fetchRaw", input: { id, message } },
    { action: "next", input: { id: "block" } },
    { action: "next", input: { id: "more" } },
    { action: "close", input: { id } },
  ]);
});

it("stops at the limit without requesting another window and releases both iterators", async () => {
  const { session, request, calls } = await open();
  request
    .mockResolvedValueOnce({
      id: "search",
      value: { uidValidity: 7, uids: [42, 41] },
    })
    .mockResolvedValueOnce({ id: "raw", value: "YQ==" })
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce([{ name: "INBOX", attributes: [] }]);
  const query = { mailbox: "INBOX" };
  const results = [];
  for await (const match of session.search({ ...query, limit: 1 })) {
    results.push(match);
    for await (const block of session.fetchRaw(match)) {
      expect(block).toEqual(Uint8Array.of(97));
      if (block.length) break;
    }
  }
  expect(results).toEqual([message]);
  expect(await session.listMailboxes()).toEqual([
    { name: "INBOX", attributes: [] },
  ]);
  expect(calls()).toEqual([
    { action: "search", input: { id, query } },
    { action: "fetchRaw", input: { id, message } },
    { action: "release", input: { id: "raw" } },
    { action: "release", input: { id: "search" } },
    { action: "listMailboxes", input: { id } },
  ]);
});

it.each([0, -1, 1.5, NaN, Infinity])(
  "rejects invalid limit %s before searching",
  async (limit) => {
    const { session, calls } = await open();
    const search = session.search({ mailbox: "INBOX", limit });
    await expect(search[Symbol.asyncIterator]().next()).rejects.toThrow(
      "native.plugins.networkLimit",
    );
    expect(calls()).toEqual([]);
  },
);

it("does not turn early return into an expired-cursor failure", async () => {
  const { session, request } = await open();
  request
    .mockResolvedValueOnce({ id: "old", value: "YQ==" })
    .mockRejectedValueOnce(new Error("native.plugins.imapFailed"));
  const cursor = session.fetchRaw(message)[Symbol.asyncIterator]();
  expect(await cursor.next()).toEqual({
    value: Uint8Array.of(97),
    done: false,
  });
  await expect(cursor.return!()).resolves.toMatchObject({ done: true });
  expect(request).toHaveBeenCalledTimes(3);
});

it("does not retry or report success after a failed partial fetch", async () => {
  const { session, request } = await open();
  request
    .mockResolvedValueOnce({ id: "first", value: "YQ==" })
    .mockRejectedValueOnce(new Error("native.plugins.imapIdentityChanged"));
  const stream = session.fetchRaw(message)[Symbol.asyncIterator]();
  await expect(stream.next()).resolves.toEqual({
    done: false,
    value: Uint8Array.of(97),
  });
  await expect(stream.next()).rejects.toThrow(
    "native.plugins.imapIdentityChanged",
  );
  await expect(stream.next()).resolves.toMatchObject({ done: true });
  expect(request).toHaveBeenCalledTimes(3);
});

it("invalidates buffered matches after an identity change inside the loop", async () => {
  const { session, request } = await open();
  request
    .mockResolvedValueOnce({
      id: "search",
      value: { uidValidity: 7, uids: [42, 41] },
    })
    .mockRejectedValueOnce(new Error("native.plugins.imapIdentityChanged"))
    .mockResolvedValueOnce(null);
  const search = session.search({ mailbox: "INBOX" })[Symbol.asyncIterator]();
  expect(await search.next()).toEqual({ done: false, value: message });
  await expect(session.fetchMetadata(message)).rejects.toThrow(
    "native.plugins.imapIdentityChanged",
  );
  await expect(search.next()).rejects.toThrow("native.plugins.imapFailed");
  await session.close();
  expect(request).toHaveBeenLastCalledWith(
    expect.objectContaining({ request: { action: "close", input: { id } } }),
  );
});

it("rejects overlapping commands without replaying either request", async () => {
  const { session, request, calls } = await open();
  request.mockResolvedValueOnce([]).mockResolvedValueOnce(null);
  const listing = session.listMailboxes();
  await expect(session.fetchMetadata(message)).rejects.toThrow(
    "native.plugins.networkLimit",
  );
  await expect(listing).resolves.toEqual([]);
  await session.close();
  expect(calls()).toEqual([
    { action: "listMailboxes", input: { id } },
    { action: "close", input: { id } },
  ]);
});

it("stops buffered search results and native requests after close", async () => {
  const { session, request } = await open();
  request
    .mockResolvedValueOnce({
      id: "search",
      value: { uidValidity: 7, uids: [42, 41] },
    })
    .mockResolvedValueOnce(null);
  const search = session.search({ mailbox: "INBOX" })[Symbol.asyncIterator]();
  expect(await search.next()).toEqual({ done: false, value: message });
  await session.close();
  await session.close();
  await expect(search.next()).rejects.toThrow("native.plugins.imapFailed");
  await expect(session.listMailboxes()).rejects.toThrow(
    "native.plugins.imapFailed",
  );
  expect(request).toHaveBeenCalledTimes(3);
});
