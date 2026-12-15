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

it("decodes bounded messages from byte arrays and fragmented streams", async () => {
  const file = {
    filename: "data.bin",
    contentType: "application/octet-stream",
  };
  const attachments = [{ ...file, dataBase64: "AP8=" }];
  const parsed = { ...draft, from: [draft.from], cc: [], replyTo: [] };
  const call = vi.fn().mockResolvedValue({ ...parsed, attachments });
  const { mime } = create(call);
  async function* source() {
    const chunk = Uint8Array.of(255);
    yield chunk;
    chunk[0] = 0;
    yield chunk;
  }
  for (const raw of [Uint8Array.of(255, 0), source()]) {
    await expect(mime.parse(raw)).resolves.toEqual({
      ...parsed,
      attachments: [{ ...file, bytes: Uint8Array.of(0, 255) }],
    });
    expect(call).toHaveBeenLastCalledWith("parse", { rawBase64: "/wA=" });
  }
});

it("passes only the credential key and explicit envelope and never retries an uncertain send", async () => {
  const request = vi
    .fn()
    .mockResolvedValueOnce("handle")
    .mockResolvedValueOnce(null)
    .mockRejectedValueOnce(new Error("native.plugins.smtpUncertain"));
  const { smtp } = create(protocolCall("outbox", request));
  const extra = { ...submission, password: "must not cross IPC" };
  await expect(smtp.send(extra)).rejects.toThrow(
    "native.plugins.smtpUncertain",
  );
  expect(request).toHaveBeenCalledTimes(3);
  expect(request).toHaveBeenNthCalledWith(1, {
    operation: "protocol",
    protocol: "outbox",
    request: {
      action: "openSendStream",
      input: {
        host: "mail.example.test",
        port: 587,
        security: "starttls",
        username: "user",
        auth: "xoauth2",
        credential: "mailToken",
        envelope: { from: "from@example.test", to: ["other@example.test"] },
      },
    },
  });
  expect(request.mock.calls.slice(1).map(([input]) => input.request)).toEqual([
    { action: "writeSendStream", input: { id: "handle", chunk: "AP8=" } },
    { action: "finishSendStream", input: { id: "handle" } },
  ]);
});

it("bounds parse before IPC, closes an oversized stream and rejects malformed attachments", async () => {
  const call = vi
    .fn()
    .mockResolvedValue({ attachments: [{ dataBase64: "AB==" }] });
  const { mime } = create(call);
  const large = new Uint8Array(1024 * 1024 + 1);
  const closed = vi.fn();
  async function* source() {
    try {
      yield large.subarray(1);
      yield Uint8Array.of(1);
      throw new Error("unexpected read");
    } finally {
      closed();
    }
  }
  for (const raw of [large, source()]) {
    await expect(mime.parse(raw)).rejects.toThrow(
      "native.plugins.networkLimit",
    );
  }
  expect(closed).toHaveBeenCalledOnce();
  expect(call).not.toHaveBeenCalled();
  await expect(mime.parse(submission.raw)).rejects.toThrow(
    "native.plugins.mimeInvalid",
  );
});

it("stages progress between slow single-byte reads, even within a Base64 quartet", async () => {
  let writes = 0;
  let eml = "";
  const call = vi.fn().mockImplementation(async (action, input) => {
    if (action === "composeHeaders")
      return "Subject: Stream\r\nMIME-Version: 1.0\r\n";
    if (action === "openSendStream") return "handle";
    if (action === "writeSendStream") {
      writes++;
      eml += atob(input.chunk);
    }
    return null;
  });
  async function* source() {
    for (const byte of [97, 98, 99, 100]) {
      const before = writes;
      yield Uint8Array.of(byte);
      expect(writes).toBeGreaterThan(before);
    }
  }
  const { mime, smtp } = create(call);
  await smtp.send({
    ...submission,
    raw: mime.compose({ ...draft, text: source(), html: "<p>Text</p>" }),
  });
  expect(eml).toContain("\r\n\r\nYWJjZA==\r\n--");
  expect(eml).toContain("\r\n\r\nPHA+VGV4dDwvcD4=\r\n--");
  expect(call).toHaveBeenLastCalledWith("finishSendStream", { id: "handle" });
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
  const sending = create(call).smtp.send({ ...extra, raw: chunks() });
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
    create(call).smtp.send({ ...submission, raw: chunks() }),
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
    create(call).smtp.send({ ...submission, raw: chunks() }),
  ).rejects.toThrow("native.plugins.mimeInvalid");
  expect(closed).toBe(true);
  expect(call).toHaveBeenCalledTimes(3);
  expect(call).toHaveBeenLastCalledWith("abortSendStream", { id: "handle" });
});

it("reuses a session without copying credentials into messages or retrying DATA", async () => {
  const call = vi.fn().mockImplementation(async (action) => {
    switch (action) {
      case "connect":
        return { id: "session", capabilities: ["DSN", "SIZE 2000"] };
      case "openSessionStream":
        return "spool";
      case "finishSendStream":
        throw new Error("native.plugins.smtpUncertain");
      case "command":
        return { code: 250, lines: ["ok"] };
    }
  });
  const session = await create(call).smtp.connect(submission);
  expect(session.capabilities).toEqual(["DSN", "SIZE 2000"]);
  await session.noop();
  await session.reset();
  await session.verify("user");
  await session.expand("team");
  await session.help("DSN");
  await expect(session.command("XINFO", "STATUS")).resolves.toEqual({
    code: 250,
    lines: ["ok"],
  });
  const envelope = {
    from: null,
    to: [{ address: "a@example.test", notify: "NEVER" }],
    envelopeId: "notice",
  } as const;
  await expect(session.send({ envelope, raw: submission.raw })).rejects.toThrow(
    "native.plugins.smtpUncertain",
  );
  await session.close();
  expect(call.mock.calls).toEqual([
    [
      "connect",
      {
        host: submission.host,
        port: 587,
        security: "starttls",
        username: "user",
        credential: "mailToken",
        auth: "xoauth2",
      },
    ],
    ["noop", { id: "session" }],
    ["reset", { id: "session" }],
    ["command", { id: "session", verb: "VRFY", argument: "user" }],
    ["command", { id: "session", verb: "EXPN", argument: "team" }],
    ["command", { id: "session", verb: "HELP", argument: "DSN" }],
    ["command", { id: "session", verb: "XINFO", argument: "STATUS" }],
    ["openSessionStream", { id: "session", envelope }],
    ["writeSendStream", { id: "spool", chunk: "AP8=" }],
    ["finishSendStream", { id: "spool" }],
    ["close", { id: "session" }],
  ]);
});

it("aborts only the staged message on a cancelled producer", async () => {
  const call = vi
    .fn()
    .mockResolvedValueOnce({ id: "session", capabilities: [] })
    .mockResolvedValueOnce("spool")
    .mockResolvedValue(null);
  const session = await create(call).smtp.connect(submission);
  async function* raw() {
    yield Uint8Array.of(1);
    throw new Error("cancelled");
  }
  await expect(
    session.send({ envelope: submission.envelope, raw: raw() }),
  ).rejects.toThrow("cancelled");
  await session.noop();
  expect(call.mock.calls.slice(3)).toEqual([
    ["abortSendStream", { id: "spool" }],
    ["noop", { id: "session" }],
  ]);
});
