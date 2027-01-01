import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { win32 } from "node:path";
import test from "node:test";
import {
  assertDescriptor,
  assertRequest,
  assertResult,
  LIBRARY_DETAILS_EXPORT,
  LIBRARY_EXPORTS,
  SOURCE_EXPORTS,
  validateLibraryDescriptor,
  validateLibraryRequest,
  validateLibraryResult,
} from "../../client/app/src/ai/document-sources/contract.js";
import defineService from "./workspace/.situate/plugins/engineering-handbook/code/service.js";

const read = (path) =>
  readFile(new URL(`./workspace/${path}`, import.meta.url), "utf8");
const manifest = JSON.parse(
  await read(".situate/plugins/engineering-handbook/code/plugin.json"),
);
const { exports: rpc } = await defineService({ pluginId: manifest.id });
const descriptionHost = { signal: new AbortController().signal };
const direct = assertDescriptor(
  await rpc.documentSourceDescribe({}, descriptionHost),
  {
    pluginId: manifest.id,
    exports: manifest.exports,
  },
);
const library = validateLibraryDescriptor(
  await rpc.documentLibraryDescribe({}, descriptionHost),
  manifest.id,
  manifest.exports,
);
const adr = "Handbook/ADR-017 - Sign-in migration.md";
const paths = [
  adr,
  "Handbook/Payment API contract.md",
  "Handbook/Release checklist.md",
];
const originals = await Promise.all(paths.map(read));
const root = "/Synthetic workspace";
const windowsRoot = String.raw`D:\O'Brien & 雪\Engineering Radar [1]`;
const macos = { available: true, platform: "macos" };
const windows = {
  available: true,
  platform: "windows",
  interpreter: String.raw`E:\System Tools\WindowsPowerShell\v1.0\powershell.exe`,
  interpreterDialect: "windowsPowerShell",
  interpreterArgs: ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"],
};

function stream(text) {
  const bytes = Buffer.byteLength(text);
  return {
    text,
    capturedBytes: bytes,
    totalBytes: bytes,
    truncated: false,
    incomplete: false,
  };
}

function fixture(capability = macos) {
  const files = new Map(
    paths.map((path, i) => [
      path,
      { path, text: originals[i], revision: `r${i}` },
    ]),
  );
  const controller = new AbortController();
  const calls = [];
  const onWindows = capability.platform === "windows";
  const handles = new Map(
    paths.map((path, i) => [
      onWindows ? win32.join(windowsRoot, path) : `${root}/${path}`,
      {
        id: `00000000-0000-4000-8000-00000000000${i + 1}`,
        size: Buffer.byteLength(originals[i]),
      },
    ]),
  );
  const command = {
    outcome: "exited",
    exitCode: 0,
    signal: null,
    stdout: stream(onWindows ? `${windowsRoot}\r\n` : `${root}\n`),
    stderr: stream(""),
  };
  const reply = {
    isError: false,
    reconciliationError: null,
    commandResult: { Ok: command },
  };
  const host = {
    signal: controller.signal,
    files: {
      async list(query) {
        calls.push(query);
        return [
          ...files.keys(),
          "Handbook/Other.md",
          "Handbook/subfolder/Release checklist.md",
        ].map((path) => ({ path, changeToken: "not-a-revision" }));
      },
      async readMany(requested) {
        calls.push(requested);
        return requested.map((path) => ({ ...files.get(path) }));
      },
    },
    process: {
      async capability() {
        calls.push("capability");
        return capability;
      },
      async run(request) {
        calls.push(request);
        return reply;
      },
    },
    documents: {
      async fromFile(path) {
        calls.push(path);
        return { original: handles.get(path) };
      },
    },
  };
  async function v1(op, args) {
    assertRequest(direct, op, args);
    return assertResult(
      direct,
      op,
      args,
      await rpc[SOURCE_EXPORTS[op]](args, host),
    );
  }
  async function v2(op, args) {
    validateLibraryRequest(library, op, args);
    const name =
      op === "details" ? LIBRARY_DETAILS_EXPORT : LIBRARY_EXPORTS[op];
    return validateLibraryResult(
      library,
      op,
      args,
      await rpc[name](args, host),
    );
  }
  return { host, calls, files, controller, handles, command, reply, v1, v2 };
}

async function findDecision(v1) {
  const page = await v1("list", { limit: 3 });
  assert.equal(page.status, "ok");
  const item = page.items.find(({ title }) => title.startsWith("ADR-017"));
  assert.equal(item.path, adr);
  return item.ref;
}

test("the consumer and Documents resolve the same three versioned handbook files", async () => {
  assert.equal(manifest.id, "engineering-handbook");
  assert.equal(manifest.name, "Engineering Handbook");
  assert.equal(manifest.schemaVersion, 3);
  assert.equal(manifest.kind, "source");
  assert.deepEqual(manifest.platforms, ["macos", "windows"]);
  assert.equal(manifest.deviceSetup, false);
  assert.deepEqual(manifest.exports.toSorted(), Object.keys(rpc).sort());
  assert.deepEqual(direct.scope, library.scope);
  assert.deepEqual(direct.scope.included, paths);
  const { calls, v1, v2 } = fixture();
  const ref = await findDecision(v1);
  assert.deepEqual(calls, [
    { roots: ["Handbook"], extensions: [".md"] },
    paths,
  ]);
  const result = await v1("content", { ref, maxChars: 2000 });
  assert.equal(result.status, "ok");
  assert.equal(result.text, originals[0]);
  assert.deepEqual(result.provenance, { ref, kind: "source-text" });
  const page = await v2("list", { limit: 3 });
  assert.equal(page.status, "ok");
  assert.equal(page.items.length, 3);
  assert.deepEqual(page.items[0].ref, ref);
  for (const [i, item] of page.items.entries()) {
    assert.equal(item.mimeType, "text/markdown");
    assert.equal(item.ref.identity, "stable");
    assert.equal(item.ref.revision, `r${i}`);
    assert.ok(originals[i].startsWith(`# ${item.title}\n`));
    const details = await v2("details", { ref: item.ref, locale: "en-US" });
    assert.equal(details.fields.length, 3);
    for (const field of details.fields) {
      assert.ok(originals[i].includes(`## ${field.label}\n`));
      assert.ok(originals[i].replaceAll("`", "").includes(field.value));
    }
  }
  assert.ok(!calls.includes("capability"));
});

test("limits are explicit and search covers filenames and body text", async () => {
  const { v1, v2 } = fixture();
  const ref = await findDecision(v1);
  for (const page of [
    await v1("list", { limit: 1 }),
    await v2("search", { limit: 1, query: ".MD" }),
  ]) {
    assert.equal(page.reason, "limit");
    assert.equal(page.items.length, 1);
  }
  const content = await v1("content", { ref, maxChars: 8 });
  assert.equal(content.reason, "limit");
  assert.equal(content.text, originals[0].slice(0, 8));
  const found = await v2("search", { query: "409 conflict", limit: 3 });
  assert.equal(found.items.length, 1);
  assert.match(found.items[0].excerpt, /409 Conflict/);
  const empty = await v2("search", { query: "Other.md", limit: 3 });
  assert.equal(empty.status, "ok");
  assert.deepEqual(empty.items, []);
});

test("out-of-scope requests never reach the host", async () => {
  const { calls, host, v1, v2 } = fixture();
  const ref = await findDecision(v1);
  calls.length = 0;
  for (const changed of [
    { source: { ...ref.source, pluginId: "another-source" } },
    { source: { ...ref.source, instanceId: "another-instance" } },
    { identity: "path" },
    { revision: undefined },
    { id: "unknown" },
    { id: "../Sources/Mail.json" },
    { id: String.raw`..\Sources\Mail.json` },
  ]) {
    const bad = { ...ref, ...changed };
    for (const result of [
      await rpc.documentSourceContent({ ref: bad, maxChars: 2000 }, host),
      await rpc.documentLibraryReadOriginal({ ref: bad }, host),
      await rpc.documentLibraryDetails({ ref: bad, locale: "en" }, host),
    ])
      assert.equal(result.status, "error");
  }
  for (const limit of [0, 1.1, direct.limits.maxItems + 1]) {
    assert.equal(
      (await rpc.documentSourceList({ limit }, host)).status,
      "error",
    );
    assert.equal(
      (await rpc.documentLibraryList({ limit }, host)).status,
      "error",
    );
  }
  for (const maxChars of [0, direct.limits.maxTextChars + 1])
    assert.equal(
      (await rpc.documentSourceContent({ ref, maxChars }, host)).status,
      "error",
    );
  const continuation = {
    source: direct.source,
    scopeId: direct.scope.id,
    operation: "list",
    query: null,
    token: "unknown",
  };
  assert.equal((await v2("list", { limit: 3, continuation })).status, "error");
  continuation.scopeId = "other";
  assert.equal(
    (await rpc.documentSourceList({ limit: 3, continuation }, host)).status,
    "error",
  );
  assert.equal(
    (await rpc.documentLibrarySearch({ limit: 3, query: " " }, host)).status,
    "error",
  );
  assert.deepEqual(calls, []);
});

test("edits invalidate old references; removing or replacing the decision leaves no fallback", async () => {
  const { calls, files, v1, v2 } = fixture();
  const ref = await findDecision(v1);
  const file = files.get(adr);
  const replacement = "Review the migration at the next architecture sync.";
  file.text = file.text.replace(file.text.split("\n\n")[2], replacement);
  file.revision = "edited";
  assert.equal(
    (await v1("content", { ref, maxChars: 2000 })).error.code,
    "not-found",
  );
  assert.equal(
    (await v2("details", { ref, locale: "en" })).error.code,
    "not-found",
  );
  assert.equal((await v2("readOriginal", { ref })).error.code, "not-found");
  const updated = await findDecision(v1);
  assert.deepEqual(updated, { ...ref, revision: "edited" });
  assert.equal(
    (await v1("content", { ref: updated, maxChars: 2000 })).text,
    file.text,
  );
  assert.equal(
    (await v2("details", { ref: updated, locale: "en" })).fields[0].value,
    replacement,
  );
  file.text = originals[1];
  file.revision = "reused-path";
  assert.equal((await v2("list", { limit: 3 })).items.length, 2);
  files.delete(adr);
  const missing = await v1("list", { limit: 3 });
  assert.equal(missing.reason, "source-partial");
  assert.ok(!missing.items.some((item) => item.path === adr));
  assert.equal(
    (await v1("content", { ref: updated, maxChars: 2000 })).error.code,
    "not-found",
  );
  assert.ok(!calls.includes("capability"));
});

for (const capability of [macos, windows]) {
  test(`${capability.platform}: only the three verified originals reach the document host`, async () => {
    const { calls, handles, v2 } = fixture(capability);
    const { items } = await v2("list", { limit: 3 });
    const request =
      capability === macos
        ? { executable: "/bin/pwd", args: ["-P"] }
        : {
            executable: windows.interpreter,
            args: [
              ...windows.interpreterArgs,
              "$ErrorActionPreference = 'Stop'; " +
                "[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false, $true); " +
                "[Console]::Out.WriteLine([Environment]::CurrentDirectory)",
            ],
          };
    for (const [i, path] of paths.entries()) {
      calls.length = 0;
      const result = await v2("readOriginal", { ref: items[i].ref });
      const absolute = [...handles.keys()][i];
      assert.deepEqual(result.document, items[i]);
      assert.equal(result.original, handles.get(absolute));
      assert.deepEqual(calls, [
        { roots: ["Handbook"], extensions: [".md"] },
        [path],
        "capability",
        request,
        [path],
        absolute,
        [path],
      ]);
    }
  });
}

test("unsupported hosts never start a process or request an original", async () => {
  for (const capability of [
    { ...macos, available: false },
    { ...windows, available: false },
    { ...windows, platform: "ios" },
    { ...windows, interpreterDialect: "posixSh" },
    { ...windows, interpreter: "powershell.exe" },
    { ...windows, interpreterArgs: ["-NoProfile", "-File"] },
    { ...windows, interpreterArgs: ["-Command"] },
    { ...windows, interpreterArgs: ["-NoProfile", "-File", "-Command"] },
  ]) {
    const { calls, v1, v2 } = fixture(capability);
    const ref = await findDecision(v1);
    assert.equal((await v2("readOriginal", { ref })).error.code, "unsupported");
    assert.equal(calls.at(-1), "capability");
  }
});

test("ambiguous or nonlocal roots never reach the document host", async () => {
  for (const [capability, invalid] of [
    [macos, ["relative\n", "/tmp/../other\n", "/one\n/two\n"]],
    [
      windows,
      [
        windowsRoot,
        `${windowsRoot}\r\nD:\\other\r\n`,
        "D:relative\r\n",
        "\\\\server\\share\r\n",
        "\\\\?\\D:\\folder\r\n",
        "D:\\folder/other\r\n",
        "D:\\folder\\..\\other\r\n",
        "D:\\folder\\\\other\r\n",
        "D:\\folder.\\other\r\n",
        "D:\\NUL.txt\r\n",
        "D:\\folder:stream\r\n",
        "D:\\bad\0path\r\n",
        "D:\\lossy\uFFFD\r\n",
      ],
    ],
  ]) {
    const { calls, command, v1, v2 } = fixture(capability);
    const ref = await findDecision(v1);
    for (const text of invalid) {
      command.stdout = stream(text);
      assert.equal(
        (await v2("readOriginal", { ref })).error.code,
        "unavailable",
      );
      assert.ok(calls.at(-1).executable);
    }
  }
});

test("failed or incomplete folder discovery cannot authorize a copy", async () => {
  const { calls, command, reply, v1, v2 } = fixture(windows);
  const ref = await findDecision(v1);
  const { stdout } = command;
  const success = { ...reply };
  const result = (patch) => ({
    commandResult: { Ok: { ...command, ...patch } },
  });
  for (const change of [
    { isError: true },
    { reconciliationError: "Synthetic host failure" },
    { commandResult: { Err: "spawnFailed" } },
    result({ outcome: "timedOut" }),
    result({ exitCode: 1 }),
    result({ stderr: stream("Warning") }),
    result({ stdout: { ...stdout, truncated: true } }),
    result({ stdout: { ...stdout, incomplete: true } }),
    result({ stdout: { ...stdout, capturedBytes: 1 } }),
  ]) {
    Object.assign(reply, success, change);
    assert.equal((await v2("readOriginal", { ref })).error.code, "unavailable");
    assert.equal(calls.at(-1).executable, windows.interpreter);
  }
  Object.assign(reply, { isError: true }, result({ outcome: "cancelled" }));
  assert.equal((await v2("readOriginal", { ref })).error.code, "cancelled");
});

test("originals must match the verified size and expose only known errors", async () => {
  const { handles, host, v1, v2 } = fixture();
  const ref = await findDecision(v1);
  handles.get(`${root}/${adr}`).size++;
  assert.equal((await v2("readOriginal", { ref })).error.code, "unavailable");
  for (const error of ["too-large", "permission", "unavailable", "cancelled"]) {
    host.documents.fromFile = async () => ({ error });
    assert.equal((await v2("readOriginal", { ref })).error.code, error);
  }
  host.documents.fromFile = async () => ({ error: "Synthetic host failure" });
  assert.equal((await v2("readOriginal", { ref })).error.code, "unavailable");
});

test("an edit during discovery or copying prevents delivery of a stale original", async () => {
  for (const duringDiscovery of [true, false]) {
    const { calls, files, host, v1, v2 } = fixture(windows);
    const ref = await findDecision(v1);
    const target = duringDiscovery ? host.process : host.documents;
    const method = duringDiscovery ? "run" : "fromFile";
    const invoke = target[method];
    target[method] = async (input) => {
      files.get(adr).revision = "changed";
      return invoke(input);
    };
    assert.equal((await v2("readOriginal", { ref })).error.code, "not-found");
    assert.equal(
      calls.includes(win32.join(windowsRoot, adr)),
      !duringDiscovery,
    );
  }
});

test("failures and cancellation never become empty results or leak host errors", async () => {
  const { calls, controller, host, v1, v2 } = fixture();
  host.files.list = async () => {
    throw new Error("Synthetic host failure");
  };
  assert.equal((await v2("list", { limit: 3 })).error.code, "unavailable");
  host.files.list = async () => {
    calls.push("list");
    controller.abort();
    return [{ path: adr }];
  };
  assert.deepEqual((await v1("list", { limit: 3 })).error, {
    code: "cancelled",
    outcome: "unknown",
  });
  assert.deepEqual((await v1("list", { limit: 3 })).error, {
    code: "cancelled",
    outcome: "not-started",
  });
  assert.deepEqual(calls, ["list"]);
  const other = fixture();
  const ref = await findDecision(other.v1);
  other.host.process.run = async () => {
    other.controller.abort();
  };
  assert.equal(
    (await other.v2("readOriginal", { ref })).error.code,
    "cancelled",
  );
  assert.ok(!other.calls.includes(`${root}/${adr}`));
});
