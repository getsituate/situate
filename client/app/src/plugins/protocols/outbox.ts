import {
  blockSize,
  managedStream,
  isBytes,
  collectBytes,
  blocks,
  decodeBytes,
  encodeBytes,
  type ByteSource,
  type ByteStream,
} from "./bytes";
import { compose, parseStream, type MimeStreamEvent } from "./mime-stream";
import type { ProtocolCall } from "./transport";

export interface MimeMailbox {
  readonly address: string;
  readonly name?: string;
}

export interface MimeDraftAttachment {
  readonly filename: string;
  readonly contentType: string;
  readonly bytes: ByteSource;
}

export interface MimeAttachment extends MimeDraftAttachment {
  readonly bytes: Uint8Array;
}

export interface MimeDraft {
  readonly from: MimeMailbox;
  readonly to: readonly MimeMailbox[];
  readonly cc?: readonly MimeMailbox[];
  readonly replyTo?: MimeMailbox;
  readonly subject: string;
  readonly text?: string | ByteSource;
  readonly html?: string | ByteSource;
  readonly attachments?:
    readonly MimeDraftAttachment[] | AsyncIterable<MimeDraftAttachment>;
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
  readonly raw: ByteSource;
}

export interface Services {
  readonly mime: {
    compose(draft: MimeDraft): ByteStream;
    parse(raw: ByteSource): Promise<MimeMessage>;
    parseStream(raw: ByteSource): AsyncIterable<MimeStreamEvent>;
  };
  readonly smtp: {
    send(submission: SmtpSubmission): Promise<void>;
  };
}

function settings({
  host,
  port,
  security,
  username,
  credential,
  auth,
  envelope,
}: Omit<SmtpSubmission, "raw">) {
  return {
    host,
    port,
    security,
    username,
    credential,
    auth,
    envelope: { from: envelope.from, to: envelope.to },
  };
}

export function create(call: ProtocolCall): Services {
  return {
    mime: {
      compose: (draft) => managedStream(compose(call, draft)),
      parseStream,
      async parse(raw) {
        const { attachments, ...message } = await call<
          Omit<MimeMessage, "attachments"> & {
            attachments: {
              filename: string;
              contentType: string;
              dataBase64: string;
            }[];
          }
        >("parse", {
          rawBase64: encodeBytes(isBytes(raw) ? raw : await collectBytes(raw)),
        });
        return {
          ...message,
          attachments: attachments.map(
            ({ filename, contentType, dataBase64 }) => ({
              filename,
              contentType,
              bytes: decodeBytes(
                dataBase64,
                blockSize,
                "native.plugins.mimeInvalid",
              ),
            }),
          ),
        };
      },
    },
    smtp: {
      async send(submission) {
        const id = await call<string>("openSendStream", settings(submission));
        try {
          for await (const chunk of blocks(submission.raw)) {
            await call<null>("writeSendStream", {
              id,
              chunk: encodeBytes(chunk),
            });
          }
        } catch (error) {
          await call("abortSendStream", { id }).catch(() => undefined);
          throw error;
        }
        await call<null>("finishSendStream", { id });
      },
    },
  };
}
