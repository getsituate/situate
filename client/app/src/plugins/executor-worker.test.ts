import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { startExecutorWorker } from "./executor-worker";
import type { ExecutorCommand, ExecutorEvent } from "./executor-protocol";

beforeEach(() => vi.stubGlobal("document", undefined));
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function worker(serviceEntry: string | null = null) {
  if (serviceEntry !== null) {
    // Node's module loader cannot import the browser worker's blob URL.
    vi.spyOn(URL, "createObjectURL").mockReturnValueOnce(
      `data:text/javascript,${encodeURIComponent(serviceEntry)}`,
    );
  }
  let receive!: (command: ExecutorCommand) => void;
  const send = vi.fn<(event: ExecutorEvent) => void>();
  startExecutorWorker({ send, receive: (handler) => (receive = handler) });
  receive({
    type: "load",
    generation: 1,
    pluginId: "archive",
    source: {
      manifest: {
        schemaVersion: 3,
        id: "archive",
        name: "Archive",
        description: "Test source",
        ...(serviceEntry !== null && { serviceEntry: "service.js" }),
        skills: [],
      },
      serviceEntry,
      uiEntry: null,
      modules: {},
      skills: [],
    },
  });
  if (serviceEntry === null) send.mockClear();
  function check(invocationId: string, script: string) {
    receive({
      type: "invoke",
      generation: 1,
      invocationId,
      kind: "check",
      name: "",
      args: {},
      script,
    });
  }
  return { receive, check, send };
}

it.each([
  ["duplicate", ["missing", "missing"]],
  ["reserved namespace", ["native.plugins.smtpFailed"]],
  ["non-string", [42]],
  ["too many codes", Array.from({ length: 65 }, (_, i) => "reason" + i)],
  ["not an array", "unavailable"],
])(
  "rejects an invalid error declaration before publishing exports: %s",
  async (_, codes) => {
    const { send } = worker(
      `export default () => ({errorCodes:${JSON.stringify(codes)}, exports:{read(){}}});`,
    );
    await vi.waitFor(() =>
      expect(send).toHaveBeenCalledExactlyOnceWith({
        type: "error",
        generation: 1,
        error: "plugins.invalidContributions",
      }),
    );
  },
);

it("keeps the original error declarations when a service changes its array", async () => {
  const { receive, send } = worker(`
    export default ({pluginErrors}) => {
      const errorCodes = ["missing"];
      return {
        ...(pluginErrors && {errorCodes}),
        exports: {
          read: (code, context) => {
            errorCodes[0] = "later";
            if (!code) throw {message:"private detail"};
            throw context.errors.create(code);
          }
        }
      };
    };
  `);
  await vi.waitFor(() =>
    expect(send).toHaveBeenCalledWith({
      type: "ready",
      generation: 1,
      tools: [],
      exports: ["read"],
      errorCodes: ["missing"],
    }),
  );
  for (const [code, expected] of [
    ["missing", { error: "native.plugins.hostFailed", pluginCode: "missing" }],
    ["later", { error: "plugins.invalidContributions" }],
    [null, { error: "native.plugins.hostFailed" }],
  ] as const) {
    const invocationId = code ?? "unknown";
    receive({
      type: "invoke",
      generation: 1,
      invocationId,
      kind: "export",
      name: "read",
      args: code,
    });
    await vi.waitFor(() =>
      expect(send).toHaveBeenLastCalledWith({
        type: "error",
        generation: 1,
        invocationId,
        ...expected,
      }),
    );
  }
});

it("exposes the native dependency chain separately from the effect outcome", async () => {
  const { receive, check, send } = worker();
  check(
    "digest",
    `
    let failure;
    try { await host.dependencies.invoke("mail", "read", {}); }
    catch (error) { failure = [error.message, error.outcome, error.dependencyChain]; }
    assert.equal(failure, ["native.plugins.dependencyFailed", "unknown", [
      {pluginId:"mail", exportName:"read", code:"incompleteThread"}
    ]]);
  `,
  );
  receive({
    type: "hostReply",
    generation: 1,
    invocationId: "digest",
    requestId: "1",
    error: "native.plugins.dependencyFailed",
    outcome: "unknown",
    dependencyChain: [
      { pluginId: "mail", exportName: "read", code: "incompleteThread" },
    ],
  });
  await vi.waitFor(() =>
    expect(send).toHaveBeenLastCalledWith({
      type: "result",
      generation: 1,
      invocationId: "digest",
      result: { passed: true, assertions: 1 },
    }),
  );
});

it("reuses pending slots after replies without capping sequential work", async () => {
  const { receive, check, send } = worker();
  const invocationId = "stream";
  check(
    invocationId,
    `
    const pending = Array.from({length: 128}, () => host.credentials.get("token"));
    let code;
    try { await host.credentials.get("token"); } catch (e) { code = e.message; }
    assert.equal(code, "native.plugins.networkLimit");
    await Promise.all(pending);
    assert.equal(await host.credentials.get("token"), "ok");
  `,
  );
  expect(send).toHaveBeenCalledTimes(128);
  const reply = (id: number) =>
    receive({
      type: "hostReply",
      generation: 1,
      invocationId,
      requestId: String(id),
      result: "ok",
    });
  for (let id = 128; id > 0; id--) reply(id);
  await vi.waitFor(() => expect(send).toHaveBeenCalledTimes(129));
  reply(129);
  await vi.waitFor(() =>
    expect(send).toHaveBeenLastCalledWith(
      expect.objectContaining({ type: "result", invocationId }),
    ),
  );
});

it("routes check sockets through the invocation host without falling back to plaintext", async () => {
  const { receive, check, send } = worker();
  check(
    "tls",
    `
    let failure;
    try {
      await host.network.connectTls({host:"example.invalid", port:443});
    } catch (error) {
      failure = [error.code, error.outcome, error.message];
    }
    assert.equal(failure, ["tls", "none", "native.plugins.tlsFailed"]);
  `,
  );
  expect(send).toHaveBeenCalledExactlyOnceWith({
    type: "host",
    generation: 1,
    invocationId: "tls",
    requestId: "1",
    request: {
      operation: "socketConnect",
      host: "example.invalid",
      port: 443,
      tls: true,
    },
  });
  receive({
    type: "hostReply",
    generation: 1,
    invocationId: "tls",
    requestId: "1",
    error: "native.plugins.tlsFailed",
    outcome: "none",
  });
  await vi.waitFor(() =>
    expect(send).toHaveBeenNthCalledWith(2, {
      type: "result",
      generation: 1,
      invocationId: "tls",
      result: { passed: true, assertions: 1 },
    }),
  );
});

it("passes only the requested document location and headers to the host", async () => {
  const { receive, check, send } = worker();
  check(
    "check",
    `
    const first = await host.documents.fromFile("/fixture/receipt.pdf");
    assert.equal(first, { size: 7 });
    const second = await host.documents.fromHttp({ url: "https://example.invalid/receipt" });
    assert.equal(second, { size: 8 });
    const third = await host.documents.fromHttp({ url: "https://example.invalid/scan", headers: { Accept: "image/png" } });
    assert.equal(third, { size: 9 });
  `,
  );
  const requests = [
    { operation: "documentFromFile", path: "/fixture/receipt.pdf" },
    {
      operation: "documentFromHttp",
      url: "https://example.invalid/receipt",
      headers: {},
    },
    {
      operation: "documentFromHttp",
      url: "https://example.invalid/scan",
      headers: { Accept: "image/png" },
    },
  ];
  for (const [index, request] of requests.entries()) {
    const requestId = String(index + 1);
    await vi.waitFor(() =>
      expect(send).toHaveBeenNthCalledWith(index + 1, {
        type: "host",
        generation: 1,
        invocationId: "check",
        requestId,
        request,
      }),
    );
    receive({
      type: "hostReply",
      generation: 1,
      invocationId: "check",
      requestId,
      result: { size: index + 7 },
    });
  }
  await vi.waitFor(() =>
    expect(send).toHaveBeenLastCalledWith({
      type: "result",
      generation: 1,
      invocationId: "check",
      result: { passed: true, assertions: 3 },
    }),
  );
});

it("aborts only the targeted invocation and discards late replies without publishing a result", async () => {
  const { receive, check, send } = worker();
  const script =
    'assert.equal(await host.documents.fromFile("/fixture/receipt.pdf"), { size: 7 });';
  check("cancelled", script);
  check("kept", script);
  expect(send).toHaveBeenCalledTimes(2);
  receive({ type: "abort", generation: 1, invocationId: "cancelled" });
  await vi.waitFor(() =>
    expect(send).toHaveBeenNthCalledWith(3, {
      type: "error",
      generation: 1,
      invocationId: "cancelled",
      error: "native.plugins.hostCancelled",
    }),
  );
  receive({
    type: "hostReply",
    generation: 1,
    invocationId: "cancelled",
    requestId: "1",
    result: { size: 7 },
  });
  receive({
    type: "hostReply",
    generation: 1,
    invocationId: "kept",
    requestId: "2",
    result: { size: 7 },
  });
  await vi.waitFor(() =>
    expect(send).toHaveBeenNthCalledWith(4, {
      type: "result",
      generation: 1,
      invocationId: "kept",
      result: { passed: true, assertions: 1 },
    }),
  );
  expect(send).toHaveBeenCalledTimes(4);
});
