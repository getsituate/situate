import { expect, it, vi } from "vitest";
import { create, type Pop3Connection } from "./pop3";
import { serviceError } from "./errors";
import { protocolCall } from "./transport";
import { collectBytes } from "./bytes";

const id = "session";
const connection: Pop3Connection = {
  host: "mail.example.test",
  port: 110,
  security: "starttls",
  username: "reader",
  credential: "mail",
  auth: "oauth",
};

async function open() {
  const request = vi.fn().mockResolvedValueOnce({ id });
  const { pop3 } = create(protocolCall("pop3", request));
  const options = { ...connection, password: "discard" };
  const session = await pop3.connect(options);
  expect(request).toHaveBeenCalledExactlyOnceWith({
    operation: "protocol",
    protocol: "pop3",
    request: { action: "connect", input: { connection } },
  });
  return {
    session,
    request,
    calls: () => request.mock.calls.slice(1).map(([call]) => call.request),
  };
}

it("uses lazy paged listings and raw byte streams on one authenticated session", async () => {
  const { session, request, calls } = await open();
  request
    .mockResolvedValueOnce({ value: [{ message: 1, uid: "a" }], done: false })
    .mockResolvedValueOnce({ value: [{ message: 2, uid: "b" }], done: true })
    .mockResolvedValueOnce({ value: [{ message: 2, size: 5 }], done: true })
    .mockResolvedValueOnce({ value: "DQo=", done: true })
    .mockResolvedValueOnce({ value: "/w0K", done: false })
    .mockResolvedValueOnce({ value: "DQo=", done: true });
  const listing = session.uidl();
  expect(calls()).toEqual([]);
  const messages = [];
  for await (const row of listing) messages.push(row);
  expect(messages).toEqual([
    { message: 1, uid: "a" },
    { message: 2, uid: "b" },
  ]);
  const sizes = [];
  for await (const row of session.list(2)) sizes.push(row);
  expect(sizes).toEqual([{ message: 2, size: 5 }]);
  expect(await collectBytes(session.top(2, 0))).toEqual(Uint8Array.of(13, 10));
  expect(await collectBytes(session.retr(2))).toEqual(
    Uint8Array.of(255, 13, 10, 13, 10),
  );
  await session.disconnect();
  expect(calls()).toEqual([
    { action: "uidl", input: { id } },
    { action: "next", input: { id } },
    { action: "list", input: { id, message: 2 } },
    { action: "top", input: { id, message: 2, lines: 0 } },
    { action: "retr", input: { id, message: 2 } },
    { action: "next", input: { id } },
    { action: "disconnect", input: { id } },
  ]);
});

it("does not interleave commands or commit after breaking a partial read", async () => {
  const { session, request, calls } = await open();
  request
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce({ value: "YQ==", done: false });
  const deletion = session.dele(1);
  await expect(session.quit()).rejects.toMatchObject({ code: "limit" });
  await deletion;
  const stream = session.retr(2)[Symbol.asyncIterator]();
  expect(await stream.next()).toEqual({
    value: Uint8Array.of(97),
    done: false,
  });
  await expect(session.quit()).rejects.toMatchObject({ code: "limit" });
  await stream.return!();
  await session.disconnect();
  await expect(session.quit()).rejects.toThrow("native.plugins.pop3Failed");
  expect(calls()).toEqual([
    { action: "dele", input: { id, message: 1 } },
    { action: "retr", input: { id, message: 2 } },
    { action: "disconnect", input: { id } },
  ]);
});

it("preserves cancellation after a partial retrieval even if cleanup fails", async () => {
  const { session, request, calls } = await open();
  const cancelled = serviceError("native.plugins.hostCancelled");
  request
    .mockResolvedValueOnce({ value: "YQ==", done: false })
    .mockRejectedValueOnce(cancelled)
    .mockRejectedValueOnce(new Error("expired"));
  await expect(collectBytes(session.retr(1))).rejects.toBe(cancelled);
  await expect(session.noop()).rejects.toThrow("native.plugins.pop3Failed");
  expect(calls().map(({ action }) => action)).toEqual([
    "retr",
    "next",
    "disconnect",
  ]);
});

it("keeps a rejected extension recoverable and never repeats an uncertain commit", async () => {
  const { session, request, calls } = await open();
  const uncertain = serviceError("native.plugins.pop3Uncertain", "unknown");
  request
    .mockRejectedValueOnce(
      serviceError("native.plugins.pop3Rejected", "failed"),
    )
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce(null)
    .mockRejectedValueOnce(uncertain);
  const command = { name: "X-INFO", args: ["1"], multiline: true };
  await expect(session.extension(command)).rejects.toMatchObject({
    outcome: "failed",
  });
  await session.rset();
  await session.dele(2);
  await expect(session.quit()).rejects.toBe(uncertain);
  await expect(session.quit()).rejects.toThrow("native.plugins.pop3Failed");
  await session.disconnect();
  expect(calls()).toEqual([
    { action: "extension", input: { id, ...command } },
    { action: "rset", input: { id } },
    { action: "dele", input: { id, message: 2 } },
    { action: "quit", input: { id } },
  ]);
});

it("does not expand a non-finite message number into a full listing", async () => {
  const { session, calls } = await open();
  await expect(
    session.uidl(NaN)[Symbol.asyncIterator]().next(),
  ).rejects.toThrow("ipc_invalid_arguments");
  expect(calls()).toEqual([]);
});
