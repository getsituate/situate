import { afterEach, expect, it, vi } from "vitest";
import { api, ApiError } from "../src/api";

afterEach(() => vi.unstubAllGlobals());

it("keeps search terms and verification codes in same-origin POST bodies", async () => {
  const send = vi.fn().mockImplementation(async () => Response.json({}));
  vi.stubGlobal("fetch", send);
  const email = "reader@example.test";
  await api.code(email);
  await api.verify("challenge", "003321");
  await api.account(email);
  await api.report("report-id");
  const requests = [
    ["code", { email }],
    ["verify", { challengeId: "challenge", code: "003321" }],
    ["account", { query: email }],
    ["report", { id: "report-id" }],
  ] as const;
  for (const [index, [route, body]] of requests.entries()) {
    expect(send).toHaveBeenNthCalledWith(index + 1, `/api/${route}`, {
      method: "POST",
      body: JSON.stringify(body),
      headers: { "Content-Type": "application/json", "X-Situate-CSRF": "1" },
      credentials: "same-origin",
      mode: "same-origin",
      redirect: "error",
      cache: "no-store",
    });
  }
});

it("returns the retry delay without exposing an error body", async () => {
  vi.stubGlobal(
    "fetch",
    async () =>
      new Response("private", {
        status: 429,
        headers: { "Retry-After": "12" },
      }),
  );
  const failure = api.session();
  await expect(failure).rejects.toBeInstanceOf(ApiError);
  await expect(failure).rejects.toMatchObject({
    status: 429,
    retryAfter: 12,
    message: expect.not.stringContaining("private"),
  });
});

it("rejects session checks without a valid lifetime", async () => {
  for (const expiresIn of [undefined, "60", 0, -1]) {
    vi.stubGlobal("fetch", async () => Response.json({ expiresIn }));
    await expect(api.session()).rejects.toBeInstanceOf(TypeError);
  }
});

it("accepts an empty sign-out response and reports a refused sign-out", async () => {
  const send = vi
    .fn()
    .mockResolvedValueOnce(new Response(null, { status: 204 }))
    .mockResolvedValueOnce(new Response(null, { status: 403 }));
  vi.stubGlobal("fetch", send);
  await expect(api.logout()).resolves.toBeUndefined();
  await expect(api.logout()).rejects.toMatchObject({ status: 403 });
});
