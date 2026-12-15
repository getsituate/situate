import { expect, it, vi } from "vitest";
import { create, type OAuthClient } from "./oauth";
import { protocolCall } from "./transport";

const client: OAuthClient = {
  connection: "account",
  clientId: "public",
  scopes: ["read"],
  resourceOrigin: "https://api.example",
  tokenUrl: "https://login.example/token",
  authorizationUrl: "https://login.example/auth",
  deviceUrl: "https://login.example/device",
  revocationUrl: "https://login.example/revoke",
  mailServers: [
    { protocol: "imap", host: "mail.example", port: 993, security: "tls" },
    { protocol: "smtp", host: "mail.example", port: 587, security: "starttls" },
  ],
};

it("uses named credentials and target connections for non-interactive grants", async () => {
  const confidential: OAuthClient = {
    ...client,
    clientAuth: { method: "client_secret_basic", credential: "app-key" },
    additionalResourceOrigins: ["https://events.example:8443"],
    authorizationParams: { prompt: "consent" },
    tokenParams: { tenant: "sample" },
    introspectionUrl: "https://login.example/status",
    mailServers: [
      { protocol: "pop3", host: "mail.example", port: 995, security: "tls" },
    ],
  };
  const target = { ...confidential, connection: "calendar" };
  const issuer = "https://login.example";
  const metadata = { issuer, tokenUrl: client.tokenUrl };
  const status = { active: true, expiresAt: 123 };
  const request = vi
    .fn()
    .mockResolvedValueOnce(metadata)
    .mockResolvedValueOnce(true)
    .mockResolvedValueOnce(status)
    .mockResolvedValueOnce(true);
  const { oauth } = create(protocolCall("oauth", request));
  expect(await oauth.discover(issuer)).toEqual(metadata);
  expect(await oauth.clientCredentials(confidential)).toBe(true);
  expect(await oauth.introspect(confidential)).toEqual(status);
  expect(await oauth.exchange("account", target, "calendar")).toBe(true);
  expect(request.mock.calls.map(([value]) => value.request)).toEqual([
    { action: "discover", input: { issuer, format: "oauth" } },
    { action: "clientCredentials", input: confidential },
    {
      action: "introspect",
      input: { client: confidential, token: "access_token" },
    },
    {
      action: "exchange",
      input: { source: "account", client: target, audience: "calendar" },
    },
  ]);
});

it("propagates an interrupted exchange without retrying", async () => {
  const request = vi.fn().mockRejectedValue(new Error("cancelled"));
  const { oauth } = create(protocolCall("oauth", request));
  await expect(oauth.exchange("source", client)).rejects.toThrow("cancelled");
  expect(request).toHaveBeenCalledTimes(1);
});

it("passes only the attempt handle between device sign-in calls", async () => {
  const prompt = {
    attempt: "one",
    userCode: "A1-B2",
    verificationUrl: "https://login.example/verify",
    expiresIn: 120,
  };
  const request = vi.fn().mockResolvedValueOnce(prompt).mockResolvedValue(true);
  const { oauth } = create(protocolCall("oauth", request));
  expect(await oauth.beginDevice(client)).toEqual(prompt);
  expect(await oauth.finishDevice(prompt.attempt)).toBe(true);
  expect(await oauth.cancelDevice("other")).toBe(true);
  expect(request.mock.calls.map(([value]) => value.request)).toEqual([
    { action: "beginDevice", input: client },
    { action: "finishDevice", input: { attempt: "one" } },
    { action: "cancelDevice", input: { attempt: "other" } },
  ]);
});

it("uses separate actions for authorization, revocation and local removal", async () => {
  const request = vi.fn().mockResolvedValue(true);
  const { oauth } = create(protocolCall("oauth", request));
  for (const action of ["authorize", "revoke", "remove"] as const) {
    expect(await oauth[action](client)).toBe(true);
    expect(request).toHaveBeenLastCalledWith({
      operation: "protocol",
      protocol: "oauth",
      request: { action, input: client },
    });
  }
});
