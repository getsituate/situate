import type { ProtocolCall } from "./transport";

export interface OAuthClient {
  connection: string;
  clientId: string;
  scopes: readonly string[];
  resourceOrigin: string;
  tokenUrl: string;
  authorizationUrl?: string;
  issuer?: string;
  deviceUrl?: string;
  revocationUrl?: string;
  mailServers?: readonly {
    protocol: "imap" | "smtp";
    host: string;
    port: number;
    security: "tls" | "starttls";
  }[];
}

export interface OAuthDevicePrompt {
  attempt: string;
  userCode: string;
  verificationUrl: string;
  expiresIn: number;
}

export interface OAuthRequest {
  client: OAuthClient;
  url: string;
  method?: "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE";
  contentType?: string;
  body?: Uint8Array;
}

export interface OAuthResponse {
  status: number;
  body: Uint8Array;
}

export interface Services {
  readonly oauth: {
    authorize(client: OAuthClient): Promise<true>;
    beginDevice(client: OAuthClient): Promise<OAuthDevicePrompt>;
    finishDevice(attempt: string): Promise<true>;
    cancelDevice(attempt: string): Promise<true>;
    request(input: OAuthRequest): Promise<OAuthResponse>;
    revoke(client: OAuthClient): Promise<true>;
    remove(client: OAuthClient): Promise<true>;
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

export function create(call: ProtocolCall): Services {
  return {
    oauth: {
      authorize: (client) => call<true>("authorize", client),
      beginDevice: (client) => call<OAuthDevicePrompt>("beginDevice", client),
      finishDevice: (attempt) => call<true>("finishDevice", { attempt }),
      cancelDevice: (attempt) => call<true>("cancelDevice", { attempt }),
      async request({ client, url, method = "GET", contentType, body }) {
        const { status, bodyBase64 } = await call<{
          status: number;
          bodyBase64: string;
        }>("request", {
          client,
          url,
          method,
          contentType,
          ...(body === undefined ? {} : { bodyBase64: encode(body) }),
        });
        if (
          typeof bodyBase64 !== "string" ||
          bodyBase64.length > 4 * Math.ceil(limit / 3)
        )
          throw new Error("native.plugins.networkFailed");
        const binary = atob(bodyBase64);
        if (binary.length > limit || btoa(binary) !== bodyBase64)
          throw new Error("native.plugins.networkFailed");
        return {
          status,
          body: Uint8Array.from(binary, (c) => c.charCodeAt(0)),
        };
      },
      revoke: (client) => call<true>("revoke", client),
      remove: (client) => call<true>("remove", client),
    },
  };
}
