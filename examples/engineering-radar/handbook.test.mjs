import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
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

function fixture() {
  const files = new Map(
    paths.map((path, i) => [
      path,
      { path, text: originals[i], revision: `r${i}` },
    ]),
  );
  const controller = new AbortController();
  const calls = [];
  const handle = {
    id: "00000000-0000-4000-8000-000000000001",
    size: Buffer.byteLength(originals[0]),
  };
  const stdout = { text: `${root}\n`, truncated: false, incomplete: false };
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
        return { available: true, platform: "macos" };
      },
      async run(request) {
        calls.push(request);
        return {
          isError: false,
          commandResult: { Ok: { outcome: "exited", exitCode: 0, stdout } },
        };
      },
    },
    documents: {
      async fromFile(path) {
        calls.push(path);
        return { original: handle };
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
  return { host, calls, files, controller, handle, stdout, v1, v2 };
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
  assert.deepEqual(manifest.platforms, ["macos"]);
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

test("only an original request uses the physical root and returns the host's handle", async () => {
  const { calls, handle, host, stdout, v1, v2 } = fixture();
  const ref = await findDecision(v1);
  const result = await v2("readOriginal", { ref });
  assert.equal(result.original, handle);
  assert.deepEqual(
    calls.filter((call) => call.executable),
    [{ executable: "/bin/pwd", args: ["-P"] }],
  );
  assert.equal(
    calls.find((call) => typeof call === "string" && call.startsWith("/")),
    `${root}/${adr}`,
  );
  assert.ok(!JSON.stringify(result).includes(root));
  for (const error of ["too-large", "permission", "unavailable"]) {
    host.documents.fromFile = async () => ({ error });
    assert.equal((await v2("readOriginal", { ref })).error.code, error);
  }
  host.documents.fromFile = async () => ({ error: "Synthetic host failure" });
  assert.equal((await v2("readOriginal", { ref })).error.code, "unavailable");
  host.documents.fromFile = async () => ({ original: handle });
  for (const text of ["relative\n", "/tmp/../other\n", "/one\n/two\n"]) {
    stdout.text = text;
    assert.equal((await v2("readOriginal", { ref })).error.code, "unavailable");
  }
  stdout.text = `${root}\n`;
  stdout.truncated = true;
  assert.equal((await v2("readOriginal", { ref })).error.code, "unavailable");
  host.process.capability = async () => ({
    available: false,
    platform: "macos",
  });
  assert.equal((await v2("readOriginal", { ref })).error.code, "unsupported");
});

test("a concurrent edit prevents delivery of a stale original", async () => {
  const { files, handle, host, v1, v2 } = fixture();
  const ref = await findDecision(v1);
  host.documents.fromFile = async () => {
    files.get(adr).revision = "changed-during-copy";
    return { original: handle };
  };
  assert.equal((await v2("readOriginal", { ref })).error.code, "not-found");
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
