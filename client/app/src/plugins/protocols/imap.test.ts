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
