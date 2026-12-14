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

export interface Services {
  readonly oauth: {
    authorize(client: OAuthClient): Promise<true>;
    beginDevice(client: OAuthClient): Promise<OAuthDevicePrompt>;
    finishDevice(attempt: string): Promise<true>;
    cancelDevice(attempt: string): Promise<true>;
    revoke(client: OAuthClient): Promise<true>;
    remove(client: OAuthClient): Promise<true>;
  };
}

export function create(call: ProtocolCall): Services {
  return {
    oauth: {
      authorize: (client) => call<true>("authorize", client),
      beginDevice: (client) => call<OAuthDevicePrompt>("beginDevice", client),
      finishDevice: (attempt) => call<true>("finishDevice", { attempt }),
      cancelDevice: (attempt) => call<true>("cancelDevice", { attempt }),
      revoke: (client) => call<true>("revoke", client),
      remove: (client) => call<true>("remove", client),
    },
  };
}
