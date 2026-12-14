import type { ProtocolCall } from "./transport";

export interface MimeMailbox {
  readonly address: string;
  readonly name?: string;
}

export interface MimeAttachment {
  readonly filename: string;
  readonly contentType: string;
  readonly bytes: Uint8Array;
}

export interface MimeDraft {
  readonly from: MimeMailbox;
  readonly to: readonly MimeMailbox[];
  readonly cc?: readonly MimeMailbox[];
  readonly replyTo?: MimeMailbox;
  readonly subject: string;
  readonly text?: string;
  readonly html?: string;
  readonly attachments?: readonly MimeAttachment[];
}

export interface MimeMessage {
  readonly from: readonly MimeMailbox[];
  readonly to: readonly MimeMailbox[];
  readonly cc: readonly MimeMailbox[];
  readonly replyTo: readonly MimeMailbox[];
  readonly subject: string | null;
  readonly text: string | null;
  readonly html: string | null;
  readonly attachments: readonly MimeAttachment[];
}

export interface SmtpSubmission {
  readonly host: string;
  readonly port: number;
  readonly security: "tls" | "starttls";
  readonly username: string;
  readonly credential: string;
  readonly auth?: "password" | "xoauth2" | "oauth";
  readonly envelope: { readonly from: string; readonly to: readonly string[] };
  readonly raw: Uint8Array;
}

export interface Services {
  readonly mime: {
    compose(draft: MimeDraft): Promise<Uint8Array>;
    parse(raw: Uint8Array): Promise<MimeMessage>;
  };
  readonly smtp: {
    send(submission: SmtpSubmission): Promise<void>;
  };
}

const limit = 1024 * 1024;

function encode(bytes: Uint8Array): string {
  if (!(bytes instanceof Uint8Array))
    throw new TypeError("ipc_invalid_arguments");
  if (bytes.length > limit) throw new RangeError("native.plugins.networkLimit");
  let binary = "";
  for (let i = 0; i < bytes.length; i += 8192) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 8192));
  }
  return btoa(binary);
}

function decode(value: string): Uint8Array {
  if (typeof value !== "string" || value.length > 4 * Math.ceil(limit / 3))
    throw new Error("native.plugins.mimeInvalid");
  let binary: string;
  try {
    binary = atob(value);
  } catch {
    throw new Error("native.plugins.mimeInvalid");
  }
  if (binary.length > limit || btoa(binary) !== value)
    throw new Error("native.plugins.mimeInvalid");
  return Uint8Array.from(binary, (char) => char.charCodeAt(0));
}

export function create(call: ProtocolCall): Services {
  return {
    mime: {
      async compose({ attachments = [], ...draft }) {
        let remaining = limit;
        if (attachments.length > 32)
          throw new RangeError("native.plugins.networkLimit");
        const parts = attachments.map(({ filename, contentType, bytes }) => {
          remaining -= bytes.byteLength;
          if (remaining < 0)
            throw new RangeError("native.plugins.networkLimit");
          return { filename, contentType, dataBase64: encode(bytes) };
        });
        const result = await call<string>("compose", {
          ...draft,
          attachments: parts,
        });
        return decode(result);
      },
      async parse(raw) {
        const { attachments, ...message } = await call<
          Omit<MimeMessage, "attachments"> & {
            attachments: {
              filename: string;
              contentType: string;
              dataBase64: string;
            }[];
          }
        >("parse", { rawBase64: encode(raw) });
        return {
          ...message,
          attachments: attachments.map(
            ({ filename, contentType, dataBase64 }) => ({
              filename,
              contentType,
              bytes: decode(dataBase64),
            }),
          ),
        };
      },
    },
    smtp: {
      async send({
        host,
        port,
        security,
        username,
        credential,
        auth,
        envelope,
        raw,
      }) {
        await call<null>("send", {
          host,
          port,
          security,
          username,
          credential,
          auth,
          envelope: { from: envelope.from, to: envelope.to },
          rawBase64: encode(raw),
        });
      },
    },
  };
}
