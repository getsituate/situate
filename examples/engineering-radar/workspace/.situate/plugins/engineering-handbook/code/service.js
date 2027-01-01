import { readHandbook, readOriginal, scope, sections } from "./handbook.js";

const source = Object.freeze({
  pluginId: "engineering-handbook",
  instanceId: "handbook",
});
const label = "Engineering Handbook";
const maxItems = scope.included.length;
const maxTextChars = 2000;

function exact(value, ...keys) {
  if (value === null || typeof value !== "object") return false;
  const prototype = Object.getPrototypeOf(value);
  return (
    (prototype === Object.prototype || prototype === null) &&
    Reflect.ownKeys(value).length === keys.length &&
    keys.every((key) =>
      Object.hasOwn(Object.getOwnPropertyDescriptor(value, key) ?? {}, "value"),
    )
  );
}

const bounded = (n, max) => Number.isInteger(n) && n > 0 && n <= max;
const nonblank = (s, max) =>
  typeof s === "string" && s.length <= max && s.trim().length > 0;
const reference = ({ id, revision }) => ({
  source,
  id,
  revision,
  identity: "stable",
});

function libraryItem(file, query) {
  const item = {
    ref: reference(file),
    title: file.title,
    mimeType: "text/markdown",
  };
  if (query) {
    const line = file.text
      .split(/\r?\n/)
      .find((s) => s.toLowerCase().includes(query));
    if (line) item.excerpt = line.trim().slice(0, 1024);
  }
  return item;
}

function validReference(ref) {
  return (
    exact(ref, "source", "id", "identity", "revision") &&
    exact(ref.source, "pluginId", "instanceId") &&
    ref.source.pluginId === source.pluginId &&
    ref.source.instanceId === source.instanceId &&
    ref.identity === "stable" &&
    nonblank(ref.id, 1024) &&
    nonblank(ref.revision, 1024)
  );
}

function describe(profile) {
  return (args, host) => {
    if (!exact(args)) throw new TypeError("Invalid document source request");
    host.signal.throwIfAborted();
    return { source, label, scope, ...profile };
  };
}

function operation(version, name, read) {
  const base = { version, source, scopeId: scope.id, operation: name };
  return async (args, host) => {
    const fail = (code, outcome = "unknown") => ({
      ...base,
      status: "error",
      error: version === 1 ? { code, outcome } : { code },
    });
    if (host.signal.aborted) return fail("cancelled", "not-started");
    try {
      const result = await read(args, host);
      host.signal.throwIfAborted();
      if (result.error) return fail(result.error);
      return { ...base, status: "ok", ...result };
    } catch (error) {
      return fail(
        host.signal.aborted || error?.name === "AbortError"
          ? "cancelled"
          : "unavailable",
      );
    }
  };
}

function bounds(limited, incomplete = false) {
  if (!limited && !incomplete) return { truncated: false };
  return {
    status: "partial",
    truncated: true,
    reason: incomplete ? "source-partial" : "limit",
  };
}

function page(version, name) {
  const search = name === "search";
  return operation(version, name, async (args, host) => {
    if (
      !(search ? exact(args, "limit", "query") : exact(args, "limit")) ||
      !bounded(args.limit, maxItems) ||
      (search && !nonblank(args.query, 4096))
    )
      return { error: "unsupported" };
    const files = await readHandbook(host);
    const query = search ? args.query.toLowerCase() : "";
    const matches = files.filter(
      ({ path, text }) =>
        path.split("/").at(-1).toLowerCase().includes(query) ||
        text.toLowerCase().includes(query),
    );
    const items = matches
      .slice(0, args.limit)
      .map((file) =>
        version === 1
          ? { ref: reference(file), title: file.title, path: file.path }
          : libraryItem(file, query),
      );
    return {
      items,
      ...bounds(matches.length > args.limit, files.length < maxItems),
    };
  });
}

function validLookup(name, args) {
  if (name === "content")
    return (
      exact(args, "ref", "maxChars") && bounded(args.maxChars, maxTextChars)
    );
  if (name === "details")
    return (
      exact(args, "ref", "locale") &&
      nonblank(args.locale, 64) &&
      /^[a-zA-Z]{2,8}(?:-[a-zA-Z0-9]{1,8})*$/.test(args.locale)
    );
  return exact(args, "ref");
}

function lookup(version, name) {
  return operation(version, name, async (args, host) => {
    if (!validLookup(name, args)) return { error: "unsupported" };
    if (!validReference(args.ref)) return { error: "permission" };
    const [file] = await readHandbook(host, args.ref.id);
    host.signal.throwIfAborted();
    if (!file || file.revision !== args.ref.revision)
      return { error: "not-found" };
    const ref = reference(file);
    if (name === "content") {
      const text = file.text.slice(0, args.maxChars);
      return {
        text,
        provenance: { ref, kind: "source-text" },
        ...bounds(text.length < file.text.length),
      };
    }
    if (name === "details") return { ref, fields: sections(file.text) };
    return { document: libraryItem(file), ...(await readOriginal(host, file)) };
  });
}

export default async function defineService() {
  return {
    exports: {
      documentSourceDescribe: describe({
        version: 1,
        capabilities: { list: {}, content: {} },
        limits: { maxItems, maxTextChars },
      }),
      documentSourceList: page(1, "list"),
      documentSourceContent: lookup(1, "content"),
      documentLibraryDescribe: describe({
        version: 2,
        searchCoverage: ["filename", "text"],
        limits: { maxItems },
      }),
      documentLibraryList: page(2, "list"),
      documentLibrarySearch: page(2, "search"),
      documentLibraryReadOriginal: lookup(2, "readOriginal"),
      documentLibraryDetails: lookup(2, "details"),
    },
  };
}
