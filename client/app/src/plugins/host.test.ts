import { expect, it, vi } from "vitest";
import { createInvocationContext } from "./host";
import { checkApi, expose, viewApi } from "./public-api";

it("exposes only the registered view and check members, including nested groups", () => {
  const openDraft = vi.fn();
  const secret = vi.fn();
  const view = expose(viewApi, { chat: { openDraft, secret }, secret });
  expect(view).toEqual({ chat: { openDraft } });
  expect(Object.isFrozen(view.chat)).toBe(true);
  expect(
    expose(checkApi, { plugin: { invokeExport: vi.fn(), secret }, secret }),
  ).not.toHaveProperty("plugin.secret");
  const service = createInvocationContext(
    "service",
    new AbortController().signal,
    vi.fn(),
    vi.fn(),
  );
  expect(service).not.toHaveProperty("chat");
});

it("reads local settings without exposing a write or choosing a different plugin", async () => {
  const request = vi.fn().mockResolvedValue("/local/tool");
  const host = createInvocationContext(
    "task",
    new AbortController().signal,
    request,
    vi.fn(),
  );
  expect(await host.deviceConfig.read("executable")).toBe("/local/tool");
  expect(request).toHaveBeenCalledExactlyOnceWith({
    operation: "deviceConfigRead",
    key: "executable",
  });
  expect(host.deviceConfig).not.toHaveProperty("write");
});

it("returns the saved workspace version without a follow-up read and scopes edits to files", async () => {
  const saved = {
    isError: true,
    change: {
      path: "notes.md",
      before: "a",
      after: "b",
      beforeRevision: "r1",
      afterRevision: "r2",
    },
    generatedTaskIds: [],
    historyRevision: null,
    warning: "history",
  };
  const request = vi.fn().mockResolvedValue(saved);
  const host = createInvocationContext(
    "view",
    new AbortController().signal,
    request,
    vi.fn(),
  );
  const edit = {
    path: "notes.md",
    expectedRevision: "r1",
    edits: [{ oldText: "a", newText: "b" }],
  };
  expect(await host.files.edit(edit)).toEqual(saved);
  expect(request).toHaveBeenCalledExactlyOnceWith({
    operation: "edit",
    ...edit,
  });
  expect(host.config).not.toHaveProperty("edit");
  expect(host.data).not.toHaveProperty("edit");
  request.mockClear();
  expect(await host.files.write("notes.md", "b", "r1")).toEqual(saved);
  expect(request).toHaveBeenCalledExactlyOnceWith({
    operation: "write",
    area: "files",
    path: "notes.md",
    text: "b",
    expectedRevision: "r1",
  });
});

it("streams a slow OAuth download through MIME into a single SMTP submission", async () => {
  vi.useFakeTimers();
  try {
    const auth = { type: "oauth" as const, connection: "account" };
    const block = btoa("x".repeat(256 * 1024));
    let reads = 0;
    let staged = 0;
    let submissions = 0;
    const host = createInvocationContext(
      "mail",
      new AbortController().signal,
      async ({ request }) => {
        const { action, input } = request as {
          action: string;
          input: { auth?: unknown; chunk: string };
        };
        switch (action) {
          case "openDownload":
            expect(input.auth).toEqual(auth);
            return { id: "download", status: 200, headers: {} };
          case "read":
            if (++reads === 2) {
              expect(staged).toBeGreaterThan(256 * 1024);
              await new Promise((resolve) => {
                setTimeout(resolve, 64_000);
              });
            }
            return reads <= 8 ? block : null;
          case "composeHeaders":
            return "From: sender@example.invalid\r\nTo: to@example.invalid\r\nSubject: Report\r\nMIME-Version: 1.0\r\n";
          case "openSendStream":
            return "message";
          case "writeSendStream": {
            const length = atob(input.chunk).length;
            expect(length).toBeLessThanOrEqual(1024 * 1024);
            staged += length;
            return null;
          }
          case "finishSendStream":
            expect(reads).toBe(9);
            submissions++;
            return null;
          default:
            throw new Error(action);
        }
      },
      vi.fn(),
    );
    const response = await host.http.request({
      url: "https://example.invalid/report",
      auth,
    });
    const from = "sender@example.invalid";
    const to = "to@example.invalid";
    const raw = host.mime.compose({
      from: { address: from },
      to: [{ address: to }],
      subject: "Report",
      text: "Attached",
      html: "<p>Attached</p>",
      attachments: [
        {
          filename: "data.bin",
          contentType: "application/octet-stream",
          bytes: response.body,
        },
      ],
    });
    const send = host.smtp.send({
      host: "mail.invalid",
      security: "tls",
      port: 465,
      auth: "oauth",
      credential: "account",
      username: from,
      envelope: { from, to: [to] },
      raw,
    });
    await vi.advanceTimersByTimeAsync(64_000);
    await send;
    expect(staged).toBeGreaterThan(2 * 1024 * 1024);
    expect(submissions).toBe(1);
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    vi.useRealTimers();
  }
});

it("keeps overlapping invocation authority in distinct immutable closures", async () => {
  const firstRequest = vi.fn(async () => "first");
  const secondRequest = vi.fn(async () => "second");
  const first = createInvocationContext(
    "first",
    new AbortController().signal,
    firstRequest,
    vi.fn(),
  );
  const second = createInvocationContext(
    "second",
    new AbortController().signal,
    secondRequest,
    vi.fn(),
  );
  expect(Object.isFrozen(first)).toBe(true);
  expect(Object.isFrozen(first.files)).toBe(true);
  expect(await second.credentials.get("token")).toBe("second");
  expect(await first.dependencies.invoke("other", "lookup", { id: 1 })).toBe(
    "first",
  );
  expect(firstRequest).toHaveBeenCalledExactlyOnceWith({
    operation: "dependenciesInvoke",
    pluginId: "other",
    exportName: "lookup",
    args: { id: 1 },
  });
  expect(secondRequest).toHaveBeenCalledExactlyOnceWith({
    operation: "credentialGet",
    name: "token",
  });
});

it("requires an observed preview acknowledgement and closes admission after abort", async () => {
  const controller = new AbortController();
  let acknowledge!: (value: unknown) => void;
  const request = vi.fn(
    () =>
      new Promise((resolve) => {
        acknowledge = resolve;
      }),
  );
  const context = createInvocationContext(
    "preview",
    controller.signal,
    request,
    vi.fn(),
  );
  let completed = false;
  const opening = context.preview.open({ viewId: "demo:main" }).then(() => {
    completed = true;
  });
  await Promise.resolve();
  expect(completed).toBe(false);
  acknowledge({ opened: true });
  await opening;
  expect(completed).toBe(true);
  controller.abort();
  expect(() => context.credentials.get("token")).toThrow();
  expect(request).toHaveBeenCalledTimes(1);
});

it("routes chat starts and one-shot prompts through the admitted service invocation", async () => {
  const controller = new AbortController();
  const start = { conversationId: "next", opened: true, started: true };
  const request = vi
    .fn()
    .mockResolvedValueOnce(start)
    .mockResolvedValueOnce("Summary");
  const context = createInvocationContext(
    "ai",
    controller.signal,
    request,
    vi.fn(),
  );
  await expect(context.ai.startChat("Review my outline")).resolves.toEqual(
    start,
  );
  await expect(
    context.ai.prompt("Summarize the outline", {
      model: "model-a",
      connectionId: "account",
    }),
  ).resolves.toBe("Summary");
  expect(request.mock.calls).toEqual([
    [
      {
        operation: "ai",
        request: { kind: "startChat", prompt: "Review my outline" },
      },
    ],
    [
      {
        operation: "ai",
        request: {
          kind: "prompt",
          prompt: "Summarize the outline",
          options: { model: "model-a", connectionId: "account" },
        },
      },
    ],
  ]);
  controller.abort();
  await expect(context.ai.prompt("Do not send")).rejects.toThrow();
  expect(request).toHaveBeenCalledTimes(2);
});

it("routes HTTP writes through native admission", async () => {
  const request = vi.fn(async () => ({ status: 200, body: "ok" }));
  const context = createInvocationContext(
    "http",
    new AbortController().signal,
    request,
    vi.fn(),
  );
  await context.network.request({
    url: "https://example.invalid",
    method: "POST",
    body: "synthetic",
  });
  expect(request).toHaveBeenCalledExactlyOnceWith({
    operation: "http",
    url: "https://example.invalid",
    method: "POST",
    body: "synthetic",
  });
});
