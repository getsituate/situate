import { contacts, events, listing, resources } from "./xml.js";

/**
 * @typedef {{ collection: string, anonymous?: boolean }} Collection
 * @typedef {Collection & { href: string }} Resource
 * @typedef {{ body: string, contentType: string } & ({ create: true, etag?: never } | { etag: string, create?: never })} Edit
 * @typedef {{ url: string, method: 'PROPFIND' | 'REPORT' | 'GET' | 'PUT', headers: Record<string, string>, body?: string }} Request
 */

function collectionUrl(collection) {
  const url = new URL(collection);
  if (
    url.protocol !== "https:" ||
    url.username ||
    url.password ||
    !url.href.endsWith("/") ||
    url.search ||
    url.hash
  ) {
    throw new TypeError("Expected an HTTPS collection URL ending in /");
  }
  return url;
}

function resolve(base, href) {
  if (typeof href !== "string" || !href.trim()) return null;
  const url = new URL(href, base);
  if (
    url.origin !== base.origin ||
    url.href !== base.origin + url.pathname ||
    !url.pathname.startsWith(base.pathname)
  )
    return null;
  return url.href;
}

/** @param {Collection} args @param {Request} options */
async function request(context, args, options) {
  const legacyRead = !context.http?.request && options.method === "GET";
  if (!legacyRead && !context.http?.request)
    throw new Error("native.plugins.unavailable");
  if (args.anonymous !== true) {
    const stored = await context.credentials.get("dav");
    let account;
    try {
      account = JSON.parse(stored);
    } catch {
      throw new Error("Invalid DAV credential format");
    }
    const { origin, authorization } = account ?? {};
    if (
      origin !== new URL(options.url).origin ||
      typeof authorization !== "string" ||
      !authorization.trim() ||
      /[\r\n]/.test(authorization)
    ) {
      throw new Error("Invalid DAV account or origin");
    }
    options.headers.Authorization = authorization;
  }
  if (legacyRead) {
    const { status, body } = await context.network.request(options);
    return { status, body, headers: {} };
  }
  const response = await context.http.request(options);
  const { status, headers } = response;
  const needsText =
    options.method === "GET"
      ? status === 200
      : options.method !== "PUT" && status === 207;
  if (needsText) return { status, headers, body: await response.text() };
  await response.close();
  return { status, headers };
}

/** @param {'PROPFIND' | 'REPORT'} method */
function query(method, build) {
  return async (args, context) => {
    const base = collectionUrl(args.collection);
    if (
      !context.http?.request ||
      !context.xml?.parse ||
      !context.xml?.stringify
    )
      throw new Error("native.plugins.unavailable");
    const body = await context.xml.stringify(build(args));
    const response = await request(context, args, {
      url: base.href,
      method,
      headers: { Depth: "1", "Content-Type": "application/xml; charset=utf-8" },
      body,
    });
    if (response.status !== 207) return { status: response.status };
    const root = await context.xml.parse(response.body);
    return {
      status: 207,
      resources: resources(root, (href) => resolve(base, href)),
    };
  };
}

/** @param {Edit} edit */
function writeHeaders({ body, contentType, create, etag }) {
  if (
    typeof body !== "string" ||
    typeof contentType !== "string" ||
    !/^[\w.+-]+\/[\w.+-]+$/.test(contentType)
  ) {
    throw new TypeError("Expected text and a media type");
  }
  const headers = { "Content-Type": contentType + "; charset=utf-8" };
  if (create === true && etag === undefined)
    return { ...headers, "If-None-Match": "*" };
  if (
    create === undefined &&
    typeof etag === "string" &&
    /^"[!#-~]*"$/.test(etag)
  ) {
    return { ...headers, "If-Match": etag };
  }
  throw new TypeError("Specify create or one strong ETag");
}

function resourceUrl({ collection, href }) {
  const url = resolve(collectionUrl(collection), href);
  if (!url || url.endsWith("/"))
    throw new TypeError("Expected a resource in this collection");
  return url;
}

function etag(headers) {
  return headers.etag?.length === 1 ? headers.etag[0] : null;
}

/** @param {Resource} args */
async function read(args, context) {
  const { status, headers, body } = await request(context, args, {
    url: resourceUrl(args),
    method: "GET",
    headers: {},
  });
  return status === 200 ? { status, etag: etag(headers), body } : { status };
}

/** @param {Resource & Edit} args */
async function write(args, context) {
  const { status, headers } = await request(context, args, {
    url: resourceUrl(args),
    method: "PUT",
    headers: writeHeaders(args),
    body: args.body,
  });
  return [200, 201, 204].includes(status)
    ? { status, etag: etag(headers) }
    : { status };
}

export default async function defineService() {
  return {
    exports: {
      list: query("PROPFIND", listing),
      events: query("REPORT", events),
      contacts: query("REPORT", contacts),
      read,
      write,
    },
  };
}
