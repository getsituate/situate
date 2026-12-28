import { randomBytes, X509Certificate } from "node:crypto";
import { readFileSync } from "node:fs";
import { request } from "node:https";
import { fileURLToPath } from "node:url";
import * as vite from "vite";
import {
  serveBrowserTests,
  startBrowserServer,
} from "../../tools/browser-server.mjs";

const actions =
  /^\/api\/(code|verify|session|logout|reports|report|accounts|account)$/;
const backendCookie = "__Host-situate-admin";

export function readTarget(receipt) {
  const lines = receipt.split("\n");
  const [api, mailpit, encoded, token] = lines;
  const port = (url, protocol) => {
    const digits = url?.split(":").at(-1);
    if (
      /^[1-9]\d{0,4}$/.test(digits) &&
      Number(digits) <= 65535 &&
      url === `${protocol}://127.0.0.1:${digits}`
    )
      return digits;
  };
  const apiPort = port(api, "https");
  const mailPort = port(mailpit, "http");
  if (
    lines.length !== 5 ||
    lines[4] !== "" ||
    !apiPort ||
    !mailPort ||
    apiPort === mailPort ||
    !/^[a-f0-9]{64}$/.test(token)
  ) {
    throw new Error("Invalid local admin target.");
  }
  const ca = new X509Certificate(Buffer.from(encoded, "base64"));
  if (!ca.ca || ca.raw.toString("base64") !== encoded)
    throw new Error("Invalid backend CA.");
  return { api, mailpit, ca: ca.toString(), token };
}

function post(target, path, body, session) {
  return new Promise((resolve, reject) => {
    const upstream = request(
      target.api + path,
      {
        method: "POST",
        agent: false,
        ca: target.ca,
        signal: AbortSignal.timeout(12000),
        headers: {
          origin: "https://127.0.0.1",
          "content-type": "application/json",
          "x-situate-csrf": "1",
          "x-situate-local-admin": target.token,
          ...(session && { cookie: `${backendCookie}=${session}` }),
        },
      },
      resolve,
    );
    upstream.on("error", reject);
    if (body) {
      body.on("aborted", () => upstream.destroy());
      body.pipe(upstream);
    } else upstream.end("{}");
  });
}

function localApi(target) {
  return {
    name: "situate-local-admin",
    config: () => ({
      server: {
        cors: false,
        // macOS can miss file events in hidden worktree directories.
        watch:
          process.platform === "darwin"
            ? { usePolling: true, interval: 250 }
            : {},
        headers: {
          "Content-Security-Policy": "frame-ancestors 'none'",
          "Referrer-Policy": "no-referrer",
        },
      },
    }),
    configureServer(server) {
      const port = server.config.server.port;
      const host = `127.0.0.1:${port}`;
      // Cookies ignore ports. Only a per-server handle crosses loopback HTTP;
      // the backend's Secure cookie stays in the proxy for its one active session.
      const cookie = `situate-dev-admin-${port}`;
      let active;
      server.middlewares.use(async (req, res, next) => {
        const { origin } = req.headers;
        if (
          req.headers.host !== host ||
          (origin && origin !== `http://${host}`)
        ) {
          return res.writeHead(403).end();
        }
        if (!req.url.startsWith("/api/")) return next();
        if (!actions.test(req.url) || req.method !== "POST")
          return res.writeHead(404).end();
        if (
          origin !== `http://${host}` ||
          req.headers["x-situate-csrf"] !== "1" ||
          req.headers["content-type"] !== "application/json"
        ) {
          return res.writeHead(403).end();
        }
        const session =
          active &&
          req.headers.cookie
            ?.split(/;\s*/)
            .includes(`${cookie}=${active.handle}`)
            ? active
            : undefined;
        res.setHeader("cache-control", "no-store");
        res.setHeader("x-situate-environment", "test");
        try {
          const response = await post(target, req.url, req, session?.token);
          for (const header of ["content-type", "retry-after"]) {
            if (response.headers[header])
              res.setHeader(header, response.headers[header]);
          }
          const set = response.headers["set-cookie"]?.[0];
          if (set?.startsWith(`${backendCookie}=`)) {
            const token = set.split(";")[0].slice(backendCookie.length + 1);
            const age = /; Max-Age=(\d+);/.exec(set)?.[1];
            if (!age || (token && !/^[a-f0-9]{64}$/.test(token))) {
              response.resume();
              return res.writeHead(502).end();
            }
            const handle = token ? randomBytes(32).toString("hex") : "";
            if (token) active = { token, handle };
            else if (active === session) active = undefined;
            res.setHeader(
              "set-cookie",
              `${cookie}=${handle}; Path=/api/; HttpOnly; SameSite=Strict; Max-Age=${age}`,
            );
          }
          res.writeHead(response.statusCode);
          response.on("error", () => res.destroy());
          response.pipe(res);
        } catch {
          res.writeHead(502).end();
        }
      });
    },
  };
}

export async function startPortal(target) {
  const probe = await post(target, "/api/session");
  probe.resume();
  if (probe.statusCode !== 401)
    throw new Error("The local admin API is unavailable.");
  return startBrowserServer(vite, {
    root: fileURLToPath(new URL("../admin", import.meta.url)),
    plugins: [localApi(target)],
  });
}

if (import.meta.main) {
  const target = readTarget(readFileSync(0, "utf8"));
  await serveBrowserTests(
    () => startPortal(target),
    (url) => {
      console.log("Sign in as admin@support.test");
      console.log(`Mailpit: ${target.mailpit}/`);
      console.log(`Admin portal: ${url}/`);
    },
  );
}
