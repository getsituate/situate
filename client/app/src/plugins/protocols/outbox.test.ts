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
