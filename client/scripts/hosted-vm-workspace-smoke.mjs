import { createInterface } from "node:readline/promises";
import { randomBytes, X509Certificate } from "node:crypto";
import { once } from "node:events";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { runCoordinated } from "../../tools/run-coordinated.mjs";
import { validateSyncHandoff } from "./native-smoke-sync-handoff.mjs";
import { checkTls } from "./native-smoke-sync.mjs";

async function hidden(prompt, seconds, signal) {
  const input = createInterface({
    input: process.stdin,
    terminal: true,
    historySize: 0,
  });
  const cancelled = new AbortController();
  const abort = () => cancelled.abort();
  input.once("SIGINT", abort);
  input.once("close", abort);
  try {
    if (!process.stdin.isRaw) throw new Error("Cannot hide terminal input.");
    process.stderr.write(`${prompt}: `);
    return await input.question("", {
      signal: AbortSignal.any([
        cancelled.signal,
        AbortSignal.timeout(seconds * 1000),
        ...(signal ? [signal] : []),
      ]),
    });
  } finally {
    input.close();
    process.stderr.write("\n");
  }
}

// The VM's second SSH socket carries one authenticated exchange per prompt.
export async function operatorBridge(token, email, ready, ask = hidden) {
  const steps = ["/email", "/publisher", "/receiver", "/upgrade"];
  let busy = false;
  const controller = new AbortController();
  const server = createServer(async (request, response) => {
    if (
      busy ||
      !steps.length ||
      request.method !== "POST" ||
      request.url !== steps[0] ||
      request.headers.authorization !== `Bearer ${token}`
    ) {
      response.writeHead(403).end();
      return;
    }
    busy = true;
    const step = steps.shift();
    try {
      let value = email;
      if (step === "/upgrade") {
        const answer = await ask(
          "Both profiles are offline. Upgrade the backend, restore the forward and type resume",
          600,
          controller.signal,
        );
        if (answer !== "resume") throw new Error();
        await ready();
        value = "ready";
      } else if (step !== "/email") {
        value = await ask(
          `Enter the ${step.slice(1)} sign-in code`,
          120,
          controller.signal,
        );
        if (!/^[0-9]{6}$/u.test(value)) throw new Error();
      }
      response.writeHead(200, { "Cache-Control": "no-store" }).end(value);
    } catch {
      steps.length = 0;
      response.writeHead(400).end();
    } finally {
      busy = false;
    }
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  return {
    port: server.address().port,
    close() {
      controller.abort();
      server.close();
      server.closeAllConnections();
    },
  };
}

async function main(args) {
  if (
    process.platform !== "darwin" ||
    !process.stdin.isTTY ||
    !process.stderr.isTTY ||
    args.length !== 2 ||
    args[0] !== "--ongoing"
  ) {
    console.error(
      "Run in a macOS terminal: bash services/backend/hosted-vm-workspace-smoke.sh --ongoing <CA certificate>",
    );
    return 2;
  }
  const ca = new X509Certificate(await readFile(args[1])).raw.toString(
    "base64",
  );
  const namespace = await hidden(
    "Service namespace (64 lowercase hex digits)",
    120,
  );
  const email = await hidden("Authorized test email address", 120);
  if (Buffer.byteLength(email) > 254 || !/^[^\s@]+@[^\s@]+$/u.test(email))
    throw new Error();
  const hostedToken = randomBytes(32).toString("hex");
  const apiPort = 25443;
  const ready = () => checkTls(apiPort, ca);
  const bridge = await operatorBridge(hostedToken, email, ready);
  let directory;
  try {
    const sync = validateSyncHandoff(
      { apiPort, ca, namespace, hostedToken, mailPort: bridge.port },
      true,
    );
    await ready();
    directory = await mkdtemp(join(tmpdir(), "situate-hosted-"));
    const file = join(directory, "handoff.json");
    await writeFile(file, JSON.stringify(sync), { flag: "wx", mode: 0o600 });
    return await runCoordinated({
      directory: process.cwd(),
      command: process.execPath,
      args: ["client/scripts/test-native.mjs", "--sync-workspace-hosted", file],
      environment: { ...process.env, SITUATE_NATIVE_EXECUTOR: "vm" },
    });
  } finally {
    bridge.close();
    if (directory) await rm(directory, { recursive: true, force: true });
  }
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
) {
  process.exitCode = await main(process.argv.slice(2)).catch(() => {
    console.error(
      "Hosted VM smoke failed. Check the CA, namespace, inbox and loopback forward.",
    );
    return 1;
  });
}
