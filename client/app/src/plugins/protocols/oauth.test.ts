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
