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
import {
  compose,
  parseStream,
  type MimeStreamEvent,
  type MimeStreamHeader,
} from "./mime-stream";
import { bindConnection } from "../connection-binding";
import { protocolCall, type ProtocolCall } from "./transport";

export interface MimeMailbox {
  readonly address: string;
  readonly name?: string;
}

export interface MimeContent {
  readonly filename?: string;
  readonly parameters?: Readonly<Record<string, string>>;
  readonly contentId?: string;
  readonly disposition?: "inline" | "attachment";
  readonly contentType: string;
  readonly bytes: ByteSource;
}

export interface MimeDraftAttachment extends MimeContent {
  readonly filename: string;
}

export interface MimeAttachment extends MimeDraftAttachment {
  readonly bytes: Uint8Array;
}

export type MimePart =
  | { readonly text: string | ByteSource }
  | { readonly html: string | ByteSource }
  | MimeContent
  | {
      readonly multipart: string;
      readonly parameters?: Readonly<Record<string, string>>;
      readonly parts: readonly MimePart[] | AsyncIterable<MimePart>;
    };

export interface MimeDraft {
  readonly messageId?: string;
  readonly inReplyTo?: readonly string[];
  readonly references?: readonly string[];
  readonly dateUnixSeconds?: number;
  readonly headers?: readonly MimeStreamHeader[];
  readonly bcc?: readonly MimeMailbox[];
  readonly body?: MimePart;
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
  readonly messageId: string | null;
  readonly inReplyTo: readonly string[];
  readonly references: readonly string[];
  readonly dateUnixSeconds: number | null;
  readonly headers: readonly MimeStreamHeader[];
  readonly bcc: readonly MimeMailbox[];
  readonly from: readonly MimeMailbox[];
  readonly to: readonly MimeMailbox[];
  readonly cc: readonly MimeMailbox[];
  readonly replyTo: readonly MimeMailbox[];
  readonly subject: string | null;
  readonly text: string | null;
  readonly html: string | null;
  readonly attachments: readonly MimeAttachment[];
}

export interface SmtpConnection {
  readonly host: string;
  readonly port: number;
  readonly security: "tls" | "starttls";
  readonly username: string;
  readonly credential: string;
  readonly auth?: "password" | "xoauth2" | "oauth";
}

export interface SmtpSubmission extends SmtpConnection {
  readonly envelope: { readonly from: string; readonly to: readonly string[] };
  readonly raw: ByteSource;
}

export interface SmtpParameter {
  readonly name: string;
  readonly value?: string;
}

export interface SmtpRecipient {
  readonly address: string;
  readonly notify?: "NEVER" | readonly ("SUCCESS" | "FAILURE" | "DELAY")[];
  readonly originalRecipient?: string;
  readonly parameters?: readonly SmtpParameter[];
}

export interface SmtpEnvelope {
  readonly from: string | null;
  readonly to: readonly (string | SmtpRecipient)[];
  readonly returnContent?: "FULL" | "HDRS";
  readonly envelopeId?: string;
  readonly size?: boolean;
  readonly smtpUtf8?: boolean;
  readonly parameters?: readonly SmtpParameter[];
  readonly allowPartial?: boolean;
}

export interface SmtpResult {
  readonly accepted: boolean;
  readonly recipients: readonly {
    readonly address: string;
    readonly code: number;
  }[];
}

export interface SmtpReply {
  readonly code: number;
  readonly lines: readonly string[];
}

export interface SmtpSession {
  readonly capabilities: readonly string[];
  send(message: {
    readonly envelope: SmtpEnvelope;
    readonly raw: ByteSource;
  }): Promise<SmtpResult>;
  command(verb: string, argument?: string): Promise<SmtpReply>;
  verify(mailbox: string): Promise<SmtpReply>;
  expand(list: string): Promise<SmtpReply>;
  help(topic?: string): Promise<SmtpReply>;
  noop(): Promise<void>;
  reset(): Promise<void>;
  close(): Promise<void>;
}

export interface Services {
  readonly mime: {
    compose(draft: MimeDraft): ByteStream;
    parse(raw: ByteSource): Promise<MimeMessage>;
    parseStream(raw: ByteSource): AsyncIterable<MimeStreamEvent>;
  };
  readonly smtp: {
    connect(connection: SmtpConnection): Promise<SmtpSession>;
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
}: SmtpConnection) {
  return {
    host,
    port,
    security,
    username,
    credential,
    auth,
  };
}

async function submit<T>(
  call: ProtocolCall,
  action: string,
  input: unknown,
  raw: ByteSource,
) {
  const id = await call<string>(action, input);
  try {
    for await (const chunk of blocks(raw)) {
      await call<null>("writeSendStream", { id, chunk: encodeBytes(chunk) });
    }
  } catch (error) {
    await call("abortSendStream", { id }).catch(() => undefined);
    throw error;
  }
  return call<T>("finishSendStream", { id });
}

function session(
  call: ProtocolCall,
  id: string,
  capabilities: string[],
): SmtpSession {
  const command = (verb: string, argument?: string) =>
    call<SmtpReply>("command", { id, verb, argument });
  return {
    capabilities,
    send: ({ envelope, raw }) =>
      submit<SmtpResult>(call, "openSessionStream", { id, envelope }, raw),
    command,
    verify: (mailbox) => command("VRFY", mailbox),
    expand: (list) => command("EXPN", list),
    help: (topic) => command("HELP", topic),
    noop: () => call("noop", { id }),
    reset: () => call("reset", { id }),
    close: () => call("close", { id }),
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
            attachments: (Omit<MimeAttachment, "bytes"> & {
              dataBase64: string;
            })[];
          }
        >("parse", {
          rawBase64: encodeBytes(isBytes(raw) ? raw : await collectBytes(raw)),
        });
        return {
          ...message,
          attachments: attachments.map(({ dataBase64, ...metadata }) => ({
            ...metadata,
            bytes: decodeBytes(
              dataBase64,
              blockSize,
              "native.plugins.mimeInvalid",
            ),
          })),
        };
      },
    },
    smtp: {
      async send(submission) {
        const { from, to } = submission.envelope;
        await submit<null>(
          call,
          "openSendStream",
          { ...settings(submission), envelope: { from, to } },
          submission.raw,
        );
      },
      async connect(connection) {
        const { id, capabilities } = await call<{
          id: string;
          capabilities: string[];
        }>("connect", settings(connection));
        return bindConnection(session(call, id, capabilities), (request) =>
          session(protocolCall("outbox", request), id, capabilities),
        );
      },
    },
  };
}
