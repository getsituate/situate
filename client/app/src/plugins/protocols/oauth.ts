import type { ProtocolCall } from "./transport";

export interface OAuthClient {
  connection: string;
  clientId: string;
  scopes: readonly string[];
  resourceOrigin: string;
  additionalResourceOrigins?: readonly string[];
  clientAuth?: {
    method: "client_secret_basic" | "client_secret_post";
    credential: string;
  };
  authorizationParams?: Readonly<Record<string, string>>;
  tokenParams?: Readonly<Record<string, string>>;
  introspectionUrl?: string;
  tokenUrl: string;
  authorizationUrl?: string;
  issuer?: string;
  deviceUrl?: string;
  revocationUrl?: string;
  mailServers?: readonly {
    protocol: "imap" | "smtp" | "pop3";
    host: string;
    port: number;
    security: "tls" | "starttls";
  }[];
}

export interface OAuthMetadata {
  issuer: string;
  tokenUrl: string;
  authorizationUrl?: string;
  deviceUrl?: string;
  revocationUrl?: string;
  introspectionUrl?: string;
  scopesSupported?: string[];
  grantTypesSupported?: string[];
  tokenEndpointAuthMethodsSupported?: string[];
  codeChallengeMethodsSupported?: string[];
}

export interface OAuthIntrospection {
  active: boolean;
  expiresAt?: number;
  issuedAt?: number;
  notBefore?: number;
}

export interface OAuthDevicePrompt {
  attempt: string;
  userCode: string;
  verificationUrl: string;
  expiresIn: number;
}

export interface Services {
  readonly oauth: {
    discover(
      issuer: string,
      format?: "oauth" | "openid",
    ): Promise<OAuthMetadata>;
    clientCredentials(client: OAuthClient): Promise<true>;
    introspect(
      client: OAuthClient,
      token?: "access_token" | "refresh_token",
    ): Promise<OAuthIntrospection>;
    exchange(
      source: string,
      client: OAuthClient,
      audience?: string,
    ): Promise<true>;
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
      discover: (issuer, format = "oauth") =>
        call<OAuthMetadata>("discover", { issuer, format }),
      clientCredentials: (client) => call<true>("clientCredentials", client),
      introspect: (client, token = "access_token") =>
        call<OAuthIntrospection>("introspect", { client, token }),
      exchange: (source, client, audience) =>
        call<true>("exchange", { source, client, audience }),
      authorize: (client) => call<true>("authorize", client),
      beginDevice: (client) => call<OAuthDevicePrompt>("beginDevice", client),
      finishDevice: (attempt) => call<true>("finishDevice", { attempt }),
      cancelDevice: (attempt) => call<true>("cancelDevice", { attempt }),
      revoke: (client) => call<true>("revoke", client),
      remove: (client) => call<true>("remove", client),
    },
  };
}
