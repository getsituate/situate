import { expect, it, vi } from "vitest";
import {
  create,
  session as resume,
  type ImapConnection,
  type ImapMessage,
} from "./imap";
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
  const request = vi.fn().mockResolvedValue(null).mockResolvedValueOnce({ id });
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

function replies(request: ReturnType<typeof vi.fn>, ...lines: string[]) {
  for (const [index, line] of lines.entries()) {
    request.mockResolvedValueOnce({
      id: index === lines.length - 1 ? null : "page",
      value: { line },
    });
  }
}

it("resumes a leased session by id and bounds both idle periods", async () => {
  const request = vi.fn().mockResolvedValueOnce({ id });
  const call = protocolCall("imap", request);
  const { imap } = create(call);
  await expect(
    imap.connect({ ...connection, idleTimeoutMs: 1800001 }),
  ).rejects.toThrow();
  await imap.connect({ ...connection, idleTimeoutMs: 1800000 });
  expect(request.mock.calls[0]![0].request.input.connection.idleTimeoutMs).toBe(
    1800000,
  );
  const session = resume(call, id);
  replies(request, "* 5 EXISTS", "X OK done");
  expect(await session.idle(1740000)).toEqual({
    lines: ["* 5 EXISTS"],
    completion: "X OK done",
  });
  expect(request.mock.calls[1]![0].request.input).toMatchObject({
    id,
    command: { lines: ["IDLE"], idleMs: 1740000 },
  });
  expect(() => session.idle(1740001)).toThrow();
});

it("uses the selected UID epoch and distinguishes UNSELECT, CLOSE and UID EXPUNGE", async () => {
  const { session, request, calls } = await open();
  replies(
    request,
    "* 5 EXISTS",
    "* OK [UIDVALIDITY 7] valid",
    "* OK [HIGHESTMODSEQ 9007199254740993] modseq",
    "X OK [READ-WRITE] done",
  );
  const selected = await session.select("INBOX", { condstore: true });
  expect(selected).toMatchObject({
    readOnly: false,
    uidValidity: 7,
    exists: 5,
    highestModSeq: "9007199254740993",
  });
  for (let i = 0; i < 3; i++) replies(request, "X OK done");
  await session.storeFlags(
    message,
    "add",
    ["\\Deleted"],
    selected.highestModSeq,
  );
  await session.uidExpunge(message);
  await session.unselect();
  replies(
    request,
    "* 1 EXISTS",
    "* OK [UIDVALIDITY 7] valid",
    "X OK [READ-ONLY] done",
  );
  const commands = () =>
    calls()
      .filter((r) => r.action === "command")
      .map((r) => r.input.command);
  expect(commands().map((c) => c.lines[0])).toEqual([
    'SELECT "INBOX" (CONDSTORE)',
    "UID STORE 42 (UNCHANGEDSINCE 9007199254740993) +FLAGS (\\Deleted)",
    "UID EXPUNGE 42",
    "UNSELECT",
  ]);
  expect(commands()[1].target).toEqual({ mailbox: "INBOX", uidValidity: 7 });
  const examined = await session.examine("INBOX");
  expect(examined.readOnly).toBe(true);
  replies(request, "X OK done");
  await session.closeMailbox(examined);
  expect(commands().at(-1)).toMatchObject({
    lines: ["CLOSE"],
    write: true,
    invalidate: true,
  });
});

it("retains compact COPYUID ranges and never widens a missing expunge target", async () => {
  const { session, request, calls } = await open();
  replies(
    request,
    "* OK [COPYUID 9 42:43 88:89] moved",
    "* 3 EXPUNGE",
    "X OK done",
  );
  const target = { mailbox: "INBOX", uidValidity: 7, uids: [42, 43] };
  expect(await session.move(target, "Archive")).toMatchObject({
    copyUid: { uidValidity: 9, source: "42:43", destination: "88:89" },
  });
  expect(calls()[0].input.command.lines).toEqual(['UID MOVE 42,43 "Archive"']);
  await expect(session.expunge(undefined!)).rejects.toThrow();
  expect(calls().map((r) => r.action)).toEqual([
    "command",
    "next",
    "next",
    "close",
  ]);
});

it("negotiates optional features and issues extended LIST and UID SEARCH", async () => {
  const { session, request, calls } = await open();
  replies(request, "* CAPABILITY IMAP4rev2 ENABLE QRESYNC", "X OK done");
  replies(request, "* ENABLED QRESYNC", "X OK done");
  replies(request, "X OK done");
  replies(request, '* ESEARCH (TAG "X") UID ALL 42:43', "X OK done");
  expect(await session.capabilities()).toEqual([
    "IMAP4rev2",
    "ENABLE",
    "QRESYNC",
  ]);
  expect(await session.enable(["QRESYNC"])).toEqual(["QRESYNC"]);
  const results = [];
  for await (const response of session.list({
    select: ["SPECIAL-USE"],
    status: ["MESSAGES", "UIDNEXT"],
  }))
    results.push(response);
  for await (const response of session.uidSearch(
    message,
    [{ atom: "OR" }, { atom: "UNSEEN" }, { atom: "FROM" }, "reader"],
    ["ALL"],
  ))
    results.push(response);
  expect(results[1]).toEqual({ line: '* ESEARCH (TAG "X") UID ALL 42:43' });
  expect(
    calls()
      .filter((r) => r.action === "command")
      .map((r) => r.input.command.lines[0]),
  ).toEqual([
    "CAPABILITY",
    "ENABLE QRESYNC",
    'LIST (SPECIAL-USE) "" "*" RETURN (STATUS (MESSAGES UIDNEXT))',
    'UID SEARCH RETURN (ALL) OR UNSEEN FROM "reader"',
  ]);
});

it("stages MIME bytes before APPEND and returns the UIDPLUS identity", async () => {
  const { session, request, calls } = await open();
  request.mockResolvedValueOnce(null).mockResolvedValueOnce(null);
  replies(request, "X OK [APPENDUID 7 42] stored");
  async function* source() {
    yield Uint8Array.of(255, 13);
    yield Uint8Array.of(10);
  }
  expect(
    await session.append("INBOX", source(), { flags: ["\\Draft"] }),
  ).toMatchObject({ message });
  expect(calls()).toEqual([
    { action: "stage", input: { id, index: 0, start: true, data: "/w0=" } },
    { action: "stage", input: { id, index: 0, start: false, data: "Cg==" } },
    {
      action: "command",
      input: {
        id,
        command: { lines: ['APPEND "INBOX" (\\Draft) ', ""], write: true },
      },
    },
  ]);
});

it("never dispatches a truncated APPEND or retries an uncertain one", async () => {
  const { session, request, calls } = await open();
  request.mockResolvedValue(null);
  async function* broken() {
    yield Uint8Array.of(1);
    throw new Error("producer stopped");
  }
  await expect(session.append("Drafts", broken())).rejects.toThrow(
    "producer stopped",
  );
  expect(calls().map((r) => r.action)).toEqual(["stage", "close"]);
  const second = await open();
  second.request.mockResolvedValueOnce(null).mockRejectedValueOnce(
    Object.assign(new Error("native.plugins.imapUncertain"), {
      outcome: "unknown",
    }),
  );
  await expect(
    second.session.append("Drafts", Uint8Array.of(1)),
  ).rejects.toMatchObject({ outcome: "unknown" });
  await second.session.close();
  await expect(second.session.noop()).rejects.toThrow(
    "native.plugins.imapFailed",
  );
  expect(second.calls().map((r) => r.action)).toEqual([
    "stage",
    "command",
    "close",
  ]);
});

it("does not let raw fetch strings mark mail read without write tracking", async () => {
  for (const raw of ["BODY[]", "binary[1]", "RFC822.TEXT"]) {
    const { session, calls } = await open();
    expect(() => session.fetch(message, [raw as "BODY"])).toThrow(
      "ipc_invalid_arguments",
    );
    expect(calls()).toEqual([]);
  }
});

it("streams a binary section without interpreting the payload as a tagged response", async () => {
  const { session, request, calls } = await open();
  request
    .mockResolvedValueOnce({
      id: "p",
      value: { line: "* 1 FETCH (BINARY[1] ~{2}" },
    })
    .mockResolvedValueOnce({ id: "q", value: { data: "AP8=" } });
  replies(request, " UID 42)", "X OK done");
  const events = [];
  for await (const event of session.fetch(message, [
    { section: "1", binary: true, offset: 0, count: 2 },
  ]))
    events.push(event);
  expect(events).toEqual([
    { line: "* 1 FETCH (BINARY[1] ~{2}" },
    { data: Uint8Array.of(0, 255) },
    { line: " UID 42)" },
    { line: "X OK done", tagged: true },
  ]);
  expect(calls()[0].input.command.lines).toEqual([
    "UID FETCH 42 (BINARY.PEEK[1]<0.2>)",
  ]);
});

it("quotes extension arguments, rejects injected commands and closes abandoned streams", async () => {
  const { session, request, calls } = await open();
  replies(request, "* X-REPLY yes", "X OK done");
  const events = session.command("X-TEST", [[{ atom: "TOKEN" }, 'a"b']]);
  const iterator = events[Symbol.asyncIterator]();
  expect((await iterator.next()).value).toEqual({ line: "* X-REPLY yes" });
  await iterator.return!();
  expect(calls()[0].input.command.lines).toEqual(['X-TEST (TOKEN "a\\"b")']);
  expect(calls()[1].action).toBe("close");
  await expect(session.noop()).rejects.toThrow();
  const next = await open();
  const injected = next.session.command("X-BAD", [{ atom: "ok\r\nX EXPUNGE" }]);
  await expect(injected[Symbol.asyncIterator]().next()).rejects.toThrow();
  expect(next.calls().map((r) => r.action)).toEqual(["close"]);
});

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
