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

it("round-trips binary bodies without replaying a rejected write", async () => {
  const call = vi.fn().mockResolvedValue({ status: 401, bodyBase64: "/wA=" });
  const { oauth } = create(call);
  const url = "https://api.example/upload";
  const result = await oauth.request({
    client,
    url,
    method: "POST",
    body: new Uint8Array([0, 255]),
  });
  expect(call).toHaveBeenCalledExactlyOnceWith("request", {
    client,
    url,
    method: "POST",
    bodyBase64: "AP8=",
  });
  expect(result).toEqual({ status: 401, body: new Uint8Array([255, 0]) });
});

it("rejects oversized uploads before IPC and malformed response bytes", async () => {
  const call = vi.fn().mockResolvedValue({ status: 200, bodyBase64: "AA" });
  const { oauth } = create(call);
  const url = "https://api.example/upload";
  await expect(
    oauth.request({ client, url, body: new Uint8Array(1048577) }),
  ).rejects.toThrow("native.plugins.networkLimit");
  expect(call).not.toHaveBeenCalled();
  await expect(oauth.request({ client, url })).rejects.toThrow(
    "native.plugins.networkFailed",
  );
});
