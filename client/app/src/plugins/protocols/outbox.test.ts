import { expect, it, vi } from "vitest";
import { create } from "./outbox";
import { protocolCall } from "./transport";

const draft = {
  from: { address: "from@example.test" },
  to: [{ address: "to@example.test" }],
  subject: "Résumé",
  text: "Plain",
  html: "<p>Text</p>",
};

const submission = {
  host: "mail.example.test",
  port: 587,
  security: "starttls",
  username: "user",
  credential: "mailToken",
  auth: "xoauth2",
  envelope: { from: "from@example.test", to: ["other@example.test"] },
  raw: new Uint8Array([0, 255]),
} as const;

it("exchanges raw EML and attachment bytes as Base64 only on the wire", async () => {
  const file = {
    filename: "data.bin",
    contentType: "application/octet-stream",
  };
  const bytes = new Uint8Array([10, 0, 255, 13]).subarray(1, 3);
  const attachments = [{ ...file, dataBase64: "AP8=" }];
  const parsed = { ...draft, from: [draft.from], cc: [], replyTo: [] };
  const call = vi
    .fn()
    .mockResolvedValueOnce("/wA=")
    .mockResolvedValueOnce({ ...parsed, attachments });
  const { mime } = create(call);
  const raw = await mime.compose({
    ...draft,
    attachments: [{ ...file, bytes }],
  });
  expect(raw).toEqual(new Uint8Array([255, 0]));
  expect(call).toHaveBeenNthCalledWith(1, "compose", { ...draft, attachments });
  await expect(mime.parse(raw)).resolves.toEqual({
    ...parsed,
    attachments: [{ ...file, bytes }],
  });
  expect(call).toHaveBeenNthCalledWith(2, "parse", { rawBase64: "/wA=" });
});

it("passes only the credential key and explicit envelope and never retries an uncertain send", async () => {
  const request = vi
    .fn()
    .mockRejectedValue(new Error("native.plugins.smtpUncertain"));
  const { smtp } = create(protocolCall("outbox", request));
  const extra = { ...submission, password: "must not cross IPC" };
  await expect(smtp.send(extra)).rejects.toThrow(
    "native.plugins.smtpUncertain",
  );
  expect(request).toHaveBeenCalledTimes(1);
  expect(request).toHaveBeenCalledWith({
    operation: "protocol",
    protocol: "outbox",
    request: {
      action: "send",
      input: {
        host: "mail.example.test",
        port: 587,
        security: "starttls",
        username: "user",
        auth: "xoauth2",
        credential: "mailToken",
        envelope: { from: "from@example.test", to: ["other@example.test"] },
        rawBase64: "AP8=",
      },
    },
  });
});

it("bounds outgoing bytes before IPC and refuses malformed Base64 replies", async () => {
  const call = vi.fn().mockResolvedValue("AB==");
  const { smtp, mime } = create(call);
  const large = new Uint8Array(1024 * 1024 + 1);
  await expect(smtp.send({ ...submission, raw: large })).rejects.toThrow(
    "native.plugins.networkLimit",
  );
  await expect(mime.parse(large)).rejects.toThrow(
    "native.plugins.networkLimit",
  );
  expect(call).not.toHaveBeenCalled();
  await expect(mime.compose(draft)).rejects.toThrow(
    "native.plugins.mimeInvalid",
  );
});

it("waits for each write, splits large views and never replays finish", async () => {
  const block = 1024 * 1024;
  const bytes = new Uint8Array(block + 4).fill(65);
  bytes.set([255, 13], block + 1);
  let resume!: () => void;
  const pending = new Promise<void>((resolve) => {
    resume = resolve;
  });
  let advanced = false;
  async function* chunks() {
    yield bytes.subarray(1, block + 3);
    advanced = true;
    yield new Uint8Array();
    yield Uint8Array.of(10);
  }
  const call = vi
    .fn()
    .mockResolvedValueOnce("handle")
    .mockReturnValueOnce(pending)
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce(null)
    .mockRejectedValueOnce(new Error("native.plugins.smtpUncertain"));
  const extra = { ...submission, password: "private" };
  const sending = create(call).smtp.sendStream(extra, chunks());
  await vi.waitFor(() => expect(call).toHaveBeenCalledTimes(2));
  expect(advanced).toBe(false);
  resume();
  await expect(sending).rejects.toThrow("native.plugins.smtpUncertain");
  const { host, port, security, username, auth, credential, envelope } =
    submission;
  const settings = {
    host,
    port,
    security,
    username,
    auth,
    credential,
    envelope,
  };
  const id = "handle";
  expect(call.mock.calls).toEqual([
    ["openSendStream", settings],
    ["writeSendStream", { id, chunk: btoa("A".repeat(block)) }],
    ["writeSendStream", { id, chunk: "/w0=" }],
    ["writeSendStream", { id, chunk: "Cg==" }],
    ["finishSendStream", { id }],
  ]);
});

it("discards a staged message when its source fails, even if cleanup fails", async () => {
  const call = vi
    .fn()
    .mockResolvedValueOnce("handle")
    .mockResolvedValueOnce(null)
    .mockRejectedValueOnce(new Error("cleanup"));
  async function* chunks() {
    yield Uint8Array.of(65);
    throw new Error("source failed");
  }
  await expect(
    create(call).smtp.sendStream(submission, chunks()),
  ).rejects.toThrow("source failed");
  expect(call.mock.calls).toEqual([
    ["openSendStream", expect.any(Object)],
    ["writeSendStream", { id: "handle", chunk: "QQ==" }],
    ["abortSendStream", { id: "handle" }],
  ]);
});

it("closes the producer and aborts on a rejected write", async () => {
  const call = vi
    .fn()
    .mockResolvedValueOnce("handle")
    .mockRejectedValueOnce(new Error("native.plugins.mimeInvalid"))
    .mockResolvedValueOnce(null);
  let closed = false;
  async function* chunks() {
    try {
      yield Uint8Array.of(0);
      throw new Error("unexpected read");
    } finally {
      closed = true;
    }
  }
  await expect(
    create(call).smtp.sendStream(submission, chunks()),
  ).rejects.toThrow("native.plugins.mimeInvalid");
  expect(closed).toBe(true);
  expect(call).toHaveBeenCalledTimes(3);
  expect(call).toHaveBeenLastCalledWith("abortSendStream", { id: "handle" });
});
