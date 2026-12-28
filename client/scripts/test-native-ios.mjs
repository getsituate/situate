import { spawn } from "node:child_process";
import {
  createHash,
  randomBytes,
  randomUUID,
  timingSafeEqual,
} from "node:crypto";
import { createServer } from "node:http";
import {
  closeSync,
  constants,
  existsSync,
  fstatSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  readFileSync,
  readdirSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir, userInfo } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { parseArgs, stripVTControlCharacters } from "node:util";
import { setTimeout as delay } from "node:timers/promises";
import { coordinated, runCoordinated } from "../../tools/run-coordinated.mjs";
import { sanitizeIpcTrace } from "../app/src-tauri/tests/support/native-ios-ipc-trace.mjs";
import {
  acquireSession,
  assertLocalPath,
  checkPrerequisites,
  prepareProjectSpec,
  run,
  sessionPaths,
  syncAppIcons,
} from "./ios-xcode.mjs";
import { fixtureTurn, responseEvents } from "./agent-e2e-fixture.mjs";
import {
  shellKitInputs,
  workerProjectSpec,
} from "./ios-shell-worker-project.mjs";
import { runChild } from "./agent-e2e-runtime.mjs";
import {
  BUNDLE,
  fingerprintApp,
  identifyContainers,
  recoverSimulator,
  registeredSimulator,
  registerSimulator,
  requireEmptySimulator,
  savePrivateJson,
  simulatorJournal,
  verifyInstalledApp,
} from "./native-ios-lease.mjs";

export { BUNDLE };
const SMOKE_IDENTITY = Object.freeze({
  identifier: BUNDLE,
  productName: "Situate Smoke",
});
const MODEL = "gpt-4.1-mini";
const UUID =
  /^[0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i;
const fail = (message) => {
  throw new Error(message);
};
export function smokeTimeoutMs(seconds = "900") {
  const value = Number(seconds);
  if (!/^\d{1,4}$/.test(seconds) || value < 1 || value > 3600)
    fail("The iOS smoke timeout must be between 1 and 3600 seconds.");
  return value * 1000;
}
export function validateSimulator(id) {
  if (typeof id !== "string" || !UUID.test(id))
    fail("An explicit simulator UUID is required.");
  return id.toUpperCase();
}
export function regularBytes(path, limit = 1048576) {
  const fd = openSync(path, constants.O_RDONLY | constants.O_NOFOLLOW);
  try {
    const stat = fstatSync(fd);
    if (!stat.isFile() || stat.size > limit || stat.nlink !== 1)
      fail("Unsafe smoke input file.");
    const bytes = readFileSync(fd);
    if (bytes.length > limit) fail("Smoke input exceeds its size limit.");
    return bytes;
  } finally {
    closeSync(fd);
  }
}

const CONTAINERS = `import json,os,pathlib,plistlib,stat,sys
base=pathlib.Path(sys.argv[1]); bundle=sys.argv[2]; found={"data":[],"bundle":[]}; total=0
for kind,relative in [("data","Data/Application"),("bundle","Bundle/Application")]:
 root=base/relative
 for ancestor in [root,*root.parents]:
  if os.path.lexists(ancestor) and stat.S_ISLNK(ancestor.lstat().st_mode): raise ValueError("unsafe container directory")
 if not root.exists(): continue
 for entry in os.scandir(root):
  total+=1
  if total>512: raise ValueError("container inventory exceeds limit")
  if not entry.is_dir(follow_symlinks=False): raise ValueError("unsafe container entry")
  file=pathlib.Path(entry.path)/".com.apple.mobile_container_manager.metadata.plist"
  if not os.path.lexists(file): continue
  fd=os.open(file,os.O_RDONLY|os.O_NOFOLLOW)
  try:
   info=os.fstat(fd)
   if not stat.S_ISREG(info.st_mode) or info.st_nlink!=1 or info.st_size>1048576: raise ValueError("unsafe metadata")
   with os.fdopen(fd,"rb",closefd=False) as stream: data=stream.read(1048577)
   if len(data)>1048576: raise ValueError("metadata exceeds limit")
   metadata=plistlib.loads(data)
   if metadata.get("MCMMetadataIdentifier")==bundle: found[kind].append(str(pathlib.Path(entry.path).resolve()))
  finally: os.close(fd)
print(json.dumps(found))`;
export async function inspectContainers(base, execute = run, bundle = BUNDLE) {
  try {
    const output = await execute("python3", ["-c", CONTAINERS, base, bundle], {
      capture: true,
    });
    const result = JSON.parse(output);
    if (
      !Array.isArray(result.data) ||
      !Array.isArray(result.bundle) ||
      result.data.length > 1 ||
      result.bundle.length > 1
    )
      fail("Ambiguous smoke container.");
    return result;
  } catch {
    fail("Could not safely inspect simulator container metadata.");
  }
}
export function claimContainer(container, runId) {
  if (
    !UUID.test(runId) ||
    lstatSync(container).isSymbolicLink() ||
    !lstatSync(container).isDirectory()
  )
    fail("Invalid smoke container reservation.");
  savePrivateJson(
    container,
    ".native-ios-smoke-owner",
    { version: 1, runId },
    true,
  );
}
export function assertOwned(container, runId) {
  const marker = JSON.parse(
    regularBytes(join(container, ".native-ios-smoke-owner"), 4096),
  );
  if (
    marker.version !== 1 ||
    marker.runId !== runId ||
    Object.keys(marker).length !== 2
  )
    fail("Smoke container ownership changed.");
}

export function sanitizeAppleDiagnostic(value, clipped = false) {
  let text = String(value ?? "");
  if (text.length > 8192) {
    text = text.slice(-8192);
    clipped = true;
  }
  if (clipped)
    text = text.includes("\n") ? text.slice(text.indexOf("\n") + 1) : "";
  return stripVTControlCharacters(text)
    .replace(/\b[a-z][a-z0-9+.-]*:\/\/[^\r\n]*/gi, "[url]")
    .replace(/\bBearer\s+[^\s]+/gi, "Bearer [redacted]")
    .replace(
      /\b(?:[a-z][a-z0-9_]*(?:token|secret|password|api_key)|authorization|token|password|secret|api[_-]?key)\s*(?:["']\s*)?[=:][^\r\n]*/gi,
      "[redacted]",
    )
    .replace(/\b[a-f0-9]{32,}\b/gi, "[redacted]")
    .replace(/(^|[\s"'(=:])\/[^\r\n]*/gm, "$1[path]")
    .split("\n")
    .filter(Boolean)
    .slice(-8)
    .join("\n")
    .slice(-2048);
}
export function appleFailureDiagnostic(details, stderr, clipped = false) {
  return {
    reason: [
      "server-exit",
      "supervisor-exit",
      "spawn-error",
      "stdin-error",
      "rpc-output-limit",
      "session-inactive",
      "tool-error",
    ].includes(details.reason)
      ? details.reason
      : "unknown",
    tool: /^[a-z_]+$/.test(details.tool ?? "") ? details.tool : null,
    exitCode: Number.isInteger(details.code) ? details.code : null,
    signal: /^SIG[A-Z0-9]+$/.test(details.signal ?? "") ? details.signal : null,
    spawnCode: /^[A-Z][A-Z0-9_]{0,30}$/.test(details.spawnCode ?? "")
      ? details.spawnCode
      : null,
    bufferedCharacters: Number.isInteger(details.bufferedCharacters)
      ? details.bufferedCharacters
      : null,
    stderr: sanitizeAppleDiagnostic(stderr, clipped),
  };
}

// Pin the group leader while MCP owns compiler processes and its stdio connection.
const APPLE_SUPERVISOR = `
const {spawn}=require('node:child_process');
process.on('SIGTERM',()=>{});
process.on('disconnect',()=>process.kill(-process.pid,'SIGKILL'));
const child=spawn('xcodebuildmcp',['mcp'],{stdio:['pipe','pipe','pipe']});
process.stdin.pipe(child.stdin); child.stdout.pipe(process.stdout); child.stderr.pipe(process.stderr);
child.stdin.on('error',()=>{});
child.once('error',(error)=>process.send({type:'ended',reason:'spawn-error',spawnCode:error.code}));
child.once('exit',(code,signal)=>process.send({type:'ended',reason:'server-exit',code,signal}));
`;

export class AppleTools {
  constructor(environment, signal) {
    signal?.throwIfAborted();
    this.signal = signal;
    this.environment = environment;
    this.next = 1;
    this.pending = new Map();
    this.buffer = "";
    this.stderr = "";
    this.stderrClipped = false;
    this.child = spawn(process.execPath, ["--eval", APPLE_SUPERVISOR], {
      env: {
        ...environment,
        XCODEBUILDMCP_ENABLED_WORKFLOWS:
          "session-management,simulator,ui-automation",
      },
      detached: true,
      stdio: ["pipe", "pipe", "pipe", "ipc"],
    });
    this.child.stderr.on("data", (chunk) => {
      const combined = this.stderr + chunk.toString();
      this.stderrClipped ||= combined.length > 8192;
      this.stderr = combined.slice(-8192);
    });
    this.child.stdout.setEncoding("utf8");
    this.child.stdout.on("data", (chunk) => {
      this.buffer += chunk;
      if (this.buffer.length > 16 * 1024 * 1024) {
        this.failure = {
          reason: "rpc-output-limit",
          bufferedCharacters: this.buffer.length,
        };
        void this.close().catch(() => {});
        return;
      }
      let end;
      while ((end = this.buffer.indexOf("\n")) >= 0) {
        const line = this.buffer.slice(0, end);
        this.buffer = this.buffer.slice(end + 1);
        let frame;
        try {
          frame = JSON.parse(line);
        } catch {
          continue;
        }
        const request = this.pending.get(frame.id);
        if (!request) continue;
        this.pending.delete(frame.id);
        if (frame.error)
          request.reject(
            new Error("Apple tool protocol rejected the request."),
          );
        else request.resolve(frame.result);
      }
    });
    const ended = (details) => {
      this.ended = true;
      this.failure ??= details;
      for (const request of this.pending.values())
        request.reject(this.failureError(this.failure));
      this.pending.clear();
    };
    this.child.on("error", (error) =>
      ended({ reason: "spawn-error", spawnCode: error.code }),
    );
    this.child.on("exit", (code, signal) =>
      ended({ reason: "supervisor-exit", code, signal }),
    );
    this.child.on("message", (message) => {
      if (message.type === "ended") ended(message);
    });
    this.child.stdin.on("error", (error) =>
      ended({ reason: "stdin-error", spawnCode: error.code }),
    );
    this.abort = () => {
      void this.close().catch(() => {});
    };
    signal?.addEventListener("abort", this.abort, { once: true });
  }
  failureError(details) {
    const error = new Error("Apple tool operation failed.");
    const tool = this.lastTool;
    error.code = "apple-" + details.reason;
    Object.defineProperty(error, "diagnostic", {
      get: () =>
        appleFailureDiagnostic(
          { ...details, tool },
          this.stderr + (details.message ? "\n" + details.message : ""),
          this.stderrClipped,
        ),
    });
    return error;
  }
  rpc(method, params) {
    if (this.ended || this.closing)
      return Promise.reject(
        this.failureError(this.failure ?? { reason: "session-inactive" }),
      );
    const id = this.next++;
    return new Promise((resolvePromise, reject) => {
      this.pending.set(id, { resolve: resolvePromise, reject });
      this.child.stdin.write(
        JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n",
      );
    });
  }
  async initialize() {
    await this.rpc("initialize", {
      protocolVersion: "2024-11-05",
      capabilities: {},
      clientInfo: { name: "situate-native-ios", version: "1" },
    });
    this.child.stdin.write(
      JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }) +
        "\n",
    );
  }
  async call(name, args = {}) {
    this.lastTool = name;
    const result = await this.rpc("tools/call", { name, arguments: args });
    const response = result?.structuredContent?.result;
    if (
      result?.isError ||
      result?.structuredContent?.didError ||
      response?.didError
    ) {
      const message =
        response?.error ??
        result.structuredContent?.error ??
        result.content
          ?.filter((part) => part.type === "text")
          .map((part) => part.text)
          .join("\n");
      const errors = response?.diagnostics?.errors;
      throw this.failureError({
        reason: "tool-error",
        message: Array.isArray(errors)
          ? [message, ...errors.slice(-6).map((error) => error?.message)]
              .filter((line) => typeof line === "string")
              .join("\n")
          : message,
      });
    }
    return result;
  }
  async pressHome(signal) {
    signal.throwIfAborted();
    const { promise: cancelled, reject } = Promise.withResolvers();
    const abort = () => {
      // Drain the session before cleanup so an in-flight button cannot fire later.
      void this.close().then(() => reject(signal.reason), reject);
    };
    signal.addEventListener("abort", abort, { once: true });
    try {
      await Promise.race([
        this.call("button", { buttonType: "home" }),
        cancelled,
      ]);
    } finally {
      signal.removeEventListener("abort", abort);
      if (signal.aborted) {
        await this.close();
        signal.throwIfAborted();
      }
    }
  }
  async launchSmokeApp(simulatorId, variables, signal, execute = run) {
    simulatorId = validateSimulator(simulatorId);
    const childEnvironment = Object.fromEntries(
      Object.entries(variables).map(([name, value]) => [
        `SIMCTL_CHILD_${name}`,
        value,
      ]),
    );
    // The logging tool opens a PTY and launches again to discover the PID.
    const receipt = await execute(
      "/usr/bin/xcrun",
      ["simctl", "launch", "--terminate-running-process", simulatorId, BUNDLE],
      {
        env: { ...this.environment, ...childEnvironment },
        capture: true,
        signal,
      },
    );
    const prefix = `${BUNDLE}: `;
    const pid = Number(receipt.slice(prefix.length));
    if (!Number.isSafeInteger(pid) || pid < 2 || receipt !== `${prefix}${pid}`)
      fail("The iOS smoke launch has no process identity.");
    return pid;
  }
  close() {
    if (this.closing) return this.closing;
    this.signal?.removeEventListener("abort", this.abort);
    this.closing = new Promise((done, reject) => {
      if (
        !this.child.pid ||
        this.child.exitCode !== null ||
        this.child.signalCode !== null
      ) {
        done();
        return;
      }
      let escalation, deadline;
      const kill = (signal) => {
        if (this.child.exitCode !== null || this.child.signalCode !== null)
          return;
        try {
          process.kill(-this.child.pid, signal);
        } catch (error) {
          if (error.code !== "ESRCH")
            reject(new Error("Apple tool cleanup failed."));
        }
      };
      this.child.once("close", () => {
        clearTimeout(escalation);
        clearTimeout(deadline);
        done();
      });
      kill("SIGTERM");
      escalation = setTimeout(() => kill("SIGKILL"), 1000);
      deadline = setTimeout(
        () => reject(new Error("Apple tool session did not drain.")),
        3000,
      );
    });
    return this.closing;
  }
}
export function toolData(result) {
  const data =
    result.structuredContent?.data ?? result.structuredContent?.result;
  if (data) return data.artifacts ?? data;
  return (
    result.content
      ?.filter((part) => part.type === "text")
      .map((part) => part.text)
      .join("\n") ?? ""
  );
}
export function requireSimulator(
  result,
  simulatorId,
  states = ["Booted", "Shutdown"],
) {
  const selected = toolData(result).simulators?.find(
    (device) => device.simulatorId?.toUpperCase() === simulatorId,
  );
  if (
    !selected?.isAvailable ||
    !/^iOS\b/.test(selected.runtime) ||
    !states.includes(selected.state)
  )
    fail("The explicit iOS simulator is unavailable or busy.");
  return selected;
}

export function checkDefaults(result, expected) {
  const data = toolData(result);
  const actual = data.profiles?.[data.currentProfile];
  if (
    !actual ||
    Object.entries(expected).some(([key, value]) => actual[key] !== value)
  )
    fail("Apple build defaults do not match the smoke session.");
}

const onboardingPhases = ["onboarding", "resume", "guided"];

export async function startProvider(
  runId,
  supervisor,
  shellPreview = false,
  shellWorker = false,
) {
  const token = randomBytes(32).toString("hex");
  const reports = new Map();
  const listeners = new Map();
  const recordName = `plugin_${createHash("sha256").update("native-ios-worker").digest("hex").slice(0, 16)}_record`;
  let phase = "exercise";
  let requests = 0;
  let onboardingRequests = 0;
  let modelLists = 0;
  const foreground = Promise.withResolvers();
  const onboardingModel = "gpt-4o-mini";
  const dispatchCounts = { main: 0, title: 0, comment: 0, compaction: 0 };
  let fixtureFailure = null;
  let shellResult = null;
  let waitingForForeground = false;
  const fixtureEvidence = () => ({
    requests: Math.min(requests, 25),
    failure: fixtureFailure,
    shell: shellResult,
    waitingForForeground,
  });
  const server = createServer(async (request, response) => {
    let fixtureStage;
    try {
      const supplied = Buffer.from(request.headers.authorization ?? "");
      const expected = Buffer.from(`Bearer ${token}`);
      if (
        supplied.length !== expected.length ||
        !timingSafeEqual(supplied, expected)
      ) {
        response.writeHead(401).end();
        return;
      }
      if (request.method === "GET" && request.url === "/v1/models") {
        modelLists++;
        if (
          modelLists !== { onboarding: 1, guided: 2, exercise: 3 }[phase] ||
          (phase === "guided" && onboardingRequests !== 2)
        ) {
          response.writeHead(400).end();
          return;
        }
        response.writeHead(200, { "content-type": "application/json" });
        const data = [{ id: onboardingModel }];
        if (phase === "exercise") data.push({ id: MODEL });
        response.end(JSON.stringify({ data }));
        return;
      }
      if (phase === "exercise" && request.url === "/v1/responses")
        fixtureStage = "request";
      let bytes = 0;
      const chunks = [];
      for await (const chunk of request) {
        bytes += chunk.length;
        if (bytes > 1048576) fail("Fixture request exceeds its size limit.");
        chunks.push(chunk);
      }
      const body = JSON.parse(Buffer.concat(chunks));
      if (request.method !== "POST") {
        response.writeHead(405).end();
        return;
      }
      if (request.url === "/report") {
        if (
          body.version !== 1 ||
          body.runId !== runId ||
          !UUID.test(body.launchId) ||
          ![...onboardingPhases, "exercise", "reopen", "cleanup"].includes(
            body.phase,
          ) ||
          body.qualification !== "debug" ||
          body.supervisorSha256 !== supervisor ||
          typeof body.passed !== "boolean" ||
          reports.has(body.launchId)
        ) {
          response.writeHead(400).end();
          return;
        }
        reports.set(body.launchId, {
          ...body,
          providerRequests: requests,
          onboardingRequests,
          modelLists,
          dispatchCounts: { ...dispatchCounts },
          fixture: body.phase === "exercise" ? fixtureEvidence() : undefined,
        });
        listeners.get(body.launchId)?.(reports.get(body.launchId));
        listeners.delete(body.launchId);
        response.writeHead(200).end();
        return;
      }
      const setup = onboardingPhases.includes(phase);
      if (request.url === "/v1/responses" && body.model === onboardingModel)
        onboardingRequests++;
      if (
        request.url !== "/v1/responses" ||
        body.model !== (setup ? onboardingModel : MODEL) ||
        body.stream !== true
      )
        fail("Invalid native provider endpoint or model.");
      const input = body.input;
      if (!Array.isArray(input)) fail("Invalid native provider input.");
      const tools = body.tools ?? [];
      const kind = request.headers["x-situate-test-kind"];
      if (!Object.hasOwn(dispatchCounts, kind))
        fail("The native request kind is missing.");
      if (setup) {
        const guided = phase === "guided";
        if (
          modelLists !== (guided ? 2 : 1) ||
          onboardingRequests > (guided ? 14 : phase === "resume" ? 2 : 1) ||
          (!guided &&
            (kind !== "main" ||
              tools.length ||
              input.length !== 2 ||
              input[0].content !==
                "Verify that this connection can answer. Reply briefly. Do not use tools or initiate other work." ||
              input[1].role !== "user" ||
              input[1].content?.length !== 1 ||
              input[1].content[0].text !==
                "Reply briefly to confirm that this connection can answer."))
        )
          fail("Unexpected iOS onboarding provider request.");
        const { item } = fixtureTurn(body, kind);
        response.writeHead(200, { "content-type": "text/event-stream" });
        response.end(
          responseEvents(
            item,
            onboardingModel,
            onboardingRequests,
            body.max_output_tokens,
          ),
        );
        return;
      }
      if (fixtureStage) fixtureStage = "dispatch";
      if (++requests > 24 || phase !== "exercise")
        fail(
          "Unexpected native provider request outside the workspace exercise.",
        );
      dispatchCounts[kind]++;
      if (
        kind !== "main" ||
        dispatchCounts.main > (shellWorker ? 8 : shellPreview ? 7 : 4) ||
        !tools.some((tool) => tool.name === "write") ||
        (shellPreview && !tools.some((tool) => tool.name === "shell"))
      )
        fail("Unexpected native auxiliary or repeated dispatch.");
      let item;
      const message = (text) => ({
        type: "message",
        id: `msg_${requests}`,
        role: "assistant",
        status: "completed",
        content: [{ type: "output_text", text, annotations: [] }],
      });
      const call = (name, args) => ({
        type: "function_call",
        id: `fc_${requests}`,
        call_id: `call_${requests}`,
        name,
        arguments: JSON.stringify(args),
        status: "completed",
      });
      fixtureStage = "request-order";
      if (shellWorker && requests === 8) {
        if (
          !input.some(
            ({ role, content }) =>
              role === "user" &&
              JSON.stringify(content).includes(
                "Synthetic shell workspace close",
              ),
          )
        )
          fail("Unexpected workspace close test request.");
        item = call("shell", {
          command:
            "printf 'closing\\n' > ios-shell-close.txt; cat .situate/native-smoke-shell-fifo | grep never; printf late > ios-shell-close-late.txt",
          timeoutMs: 120000,
        });
      } else {
        fixtureStage = "worker-descriptor";
        // The shell-only continuation need not recapture workers stopped in the background.
        const afterBackground = shellWorker && requests >= 6;
        if (!afterBackground && !tools.some((tool) => tool.name === recordName))
          fail("Native plugin descriptor was not captured.");
        const calls = input.filter((item) => item.type === "function_call");
        const previous = calls.at(-1);
        const output =
          previous &&
          input.find(
            (item) =>
              item.type === "function_call_output" &&
              item.call_id === previous.call_id,
          );
        fixtureStage = "tool-output";
        if (!previous) {
          fixtureStage = "files-and-attachments";
          const source = JSON.stringify(input);
          const hasReference = input.some(
            ({ role, content }) =>
              role === "user" &&
              Array.isArray(content) &&
              content.some(
                ({ type, text }) =>
                  type === "input_text" &&
                  typeof text === "string" &&
                  text.includes('{"kind":"live","path":"ios-reference.txt"}'),
              ),
          );
          if (
            !hasReference ||
            source.includes("Synthetic iOS referenced source") ||
            !source.includes("Synthetic iOS attachment: retained Unicode") ||
            !source.includes("data:image/png;base64,")
          )
            fail(
              "Expected a workspace reference and inline text and image attachments.",
            );
          item = call("write", {
            path: "ios-smoke-note.txt",
            text: "Synthetic native iOS note\n",
            expectedRevision: null,
          });
        } else if (!output) fail("Native tool output is missing.");
        else if (previous.name === "write")
          item = call("read", { path: "ios-smoke-note.txt" });
        else if (previous.name === "read") {
          fixtureStage = "file-result";
          if (!JSON.stringify(output).includes("Synthetic native iOS note"))
            fail("Native file result is invalid.");
          item = call(recordName, {});
        } else if (previous.name === recordName) {
          fixtureStage = "worker-result";
          if (
            !JSON.stringify(output).includes(
              "Synthetic iOS Worker effect recorded",
            )
          )
            fail("Native Worker result is invalid.");
          item = shellPreview
            ? call("shell", {
                command: [
                  "{ printf 'keep\\n'; printf 'other\\n'; } > ios-shell.txt",
                  "cat ios-shell.txt | grep keep || exit $?",
                  ...(shellWorker
                    ? ["curl --version", 'test "$?" -eq 127']
                    : []),
                ].join("\n"),
              })
            : message("Native iOS file and Worker checks completed.");
        } else if (shellPreview && previous.name === "shell") {
          fixtureStage = "shell-result";
          const parts = output.output;
          const shell = JSON.parse(
            typeof parts === "string" ? parts : (parts?.[0]?.text ?? "{}"),
          );
          const command = shell.commandResult?.Ok;
          const error = shell.commandResult?.Err;
          shellResult = {
            request: requests,
            outcome: ["exited", "cancelled", "timedOut"].includes(
              command?.outcome,
            )
              ? command.outcome
              : null,
            error: [
              "spawnFailed",
              "waitFailed",
              "unavailable",
              "invalidRequest",
            ].includes(error)
              ? error
              : null,
            exitCode:
              Number.isInteger(command?.exitCode) &&
              command.exitCode >= 0 &&
              command.exitCode <= 255
                ? command.exitCode
                : null,
            reconciled: shell.reconciliationError === null,
            historyAdvanced: Boolean(
              shell.afterHistoryRevision &&
              shell.afterHistoryRevision !== shell.beforeHistoryRevision,
            ),
            stdoutIncomplete: command?.stdout?.incomplete === true,
          };
          if (!command || shell.reconciliationError !== null)
            fail(
              "Native iOS shell result is missing or could not be reconciled.",
            );
          if (
            requests === 5 &&
            command.exitCode === 0 &&
            command.stdout.text === "keep\n" &&
            shell.afterHistoryRevision !== shell.beforeHistoryRevision &&
            shell.afterHistoryRevision
          ) {
            item = call("shell", {
              command: shellWorker
                ? "printf 'entered\\n' > ios-shell-timeout.txt; cat .situate/native-smoke-shell-fifo | grep never; printf late > ios-shell-late.txt"
                : "printf 'entered\\n' > ios-shell-timeout.txt; i=0; while [ \"$i\" -lt 4000000 ]; do i=$((i+1)); done; printf late > ios-shell-late.txt",
              timeoutMs: shellWorker ? 120000 : 600,
            });
          } else if (
            requests === 6 &&
            command.outcome === (shellWorker ? "cancelled" : "timedOut") &&
            shell.afterHistoryRevision !== shell.beforeHistoryRevision &&
            shell.afterHistoryRevision
          ) {
            if (shellWorker) {
              waitingForForeground = true;
              await foreground.promise;
              waitingForForeground = false;
            }
            item = call("shell", {
              command:
                "test ! -e ios-shell-late.txt && cat ios-shell.txt ios-shell-timeout.txt",
            });
          } else if (
            requests === 7 &&
            command.exitCode === 0 &&
            command.stdout.text === "keep\nother\nentered\n"
          ) {
            item = message("Native iOS shell checks completed.");
          } else fail("Native iOS shell result differs from the fixture.");
        } else fail("Unexpected native tool dispatch.");
      }
      const stream = responseEvents(item, MODEL, requests)
        .split("\n")
        .map((line) => {
          if (!line.startsWith("data: ")) return line;
          const event = JSON.parse(line.slice(6));
          if (event.response?.usage)
            event.response.usage = {
              input_tokens: 32,
              output_tokens: 8,
              total_tokens: 40,
              input_tokens_details: { cached_tokens: 0 },
              output_tokens_details: { reasoning_tokens: 0 },
            };
          return "data: " + JSON.stringify(event);
        })
        .join("\n");
      const expectedStage = [
        "write",
        "read",
        recordName,
        ...(shellPreview ? ["shell", "shell", "shell"] : []),
        null,
        ...(shellWorker ? ["shell"] : []),
      ][dispatchCounts.main - 1];
      fixtureStage = "response-order";
      if ((item.type === "function_call" ? item.name : null) !== expectedStage)
        fail("Native dispatch order changed.");
      response.writeHead(200, { "content-type": "text/event-stream" });
      response.end(stream);
    } catch {
      if (fixtureStage) fixtureFailure ??= fixtureStage;
      response.writeHead(400).end();
    }
  });
  await new Promise((ready, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", ready);
  });
  const port = server.address().port;
  return {
    token,
    url: `http://127.0.0.1:${port}/v1/responses`,
    startPhase(value) {
      phase = value;
    },
    resumeForeground: foreground.resolve,
    fixtureEvidence,
    report(launchId, signal) {
      if (reports.has(launchId)) return Promise.resolve(reports.get(launchId));
      return new Promise((done, reject) => {
        const abort = () => {
          listeners.delete(launchId);
          reject(new Error("Native iOS report deadline exceeded."));
        };
        if (signal.aborted) {
          abort();
          return;
        }
        signal.addEventListener("abort", abort, { once: true });
        listeners.set(launchId, (value) => {
          signal.removeEventListener("abort", abort);
          done(value);
        });
      });
    },
    async close() {
      server.closeAllConnections();
      await new Promise((done) => {
        server.close(done);
      });
    },
  };
}

async function cliReady(path, before, ended, signal) {
  for (;;) {
    signal.throwIfAborted();
    if (ended()) fail("The Tauri iOS build session ended.");
    if (existsSync(path)) {
      const bytes = regularBytes(path, 4096).toString();
      if (bytes !== before) {
        const options = JSON.parse(bytes);
        if (
          !/^127\.0\.0\.1:\d+$/.test(options.addr) ||
          typeof options.token !== "string"
        )
          fail("Invalid Tauri build session.");
        return;
      }
    }
    await delay(50, undefined, { signal });
  }
}
export function isolatedEnvironment(environment) {
  if (
    environment.SITUATE_WORKTREE_WAIT_MS !== undefined &&
    !/^[0-9]{1,12}$/.test(environment.SITUATE_WORKTREE_WAIT_MS)
  )
    fail("Invalid queue timing marker.");
  if (
    environment.SITUATE_NATIVE_IOS_BUILD_HELD !== undefined &&
    !/^[a-f0-9]{12}$/.test(environment.SITUATE_NATIVE_IOS_BUILD_HELD)
  )
    fail("Invalid iOS build ownership marker.");
  if (
    environment.CARGO_BUILD_JOBS !== undefined &&
    (!/^[0-9]{1,3}$/.test(environment.CARGO_BUILD_JOBS) ||
      Number(environment.CARGO_BUILD_JOBS) < 1 ||
      Number(environment.CARGO_BUILD_JOBS) > 256)
  )
    fail("Invalid Cargo parallelism setting.");
  return Object.fromEntries(
    Object.entries(environment).filter(([key]) =>
      /^(PATH|HOME|USER|LOGNAME|SHELL|TMPDIR|LANG|LC_.+|DEVELOPER_DIR|RUSTUP_HOME|CARGO_HOME|VOLTA_HOME|SITUATE_COORDINATED_WORKTREE|SITUATE_COORDINATED_DESKTOP|SITUATE_WORKTREE_WAIT_MS|SITUATE_NATIVE_IOS_BUILD_HELD|CARGO_BUILD_JOBS)$/.test(
        key,
      ),
    ),
  );
}

function smokeTiming(onTiming, fields) {
  onTiming?.({
    type: "ios-smoke-timing",
    timestamp: new Date().toISOString(),
    ...fields,
  });
}

async function measureSmokeStep(onTiming, stage, operation, fields) {
  if (!onTiming) return operation();
  const started = performance.now();
  smokeTiming(onTiming, { ...fields, stage, status: "running" });
  let status = "failed";
  try {
    const result = await operation();
    status = "passed";
    return result;
  } finally {
    smokeTiming(onTiming, {
      ...fields,
      stage,
      status,
      durationMs: Math.round(performance.now() - started),
    });
  }
}

export function nativeFailureStage(stage) {
  return [
    "bootstrap",
    "onboarding-create",
    "onboarding-access",
    "onboarding-resume",
    "onboarding-overview",
    "onboarding-back",
    "onboarding-edit",
    "onboarding-move",
    "onboarding-return",
    "onboarding-about",
    "onboarding-chat",
    "onboarding-guided",
    "onboarding-connect",
    "onboarding-check",
    "onboarding-method",
    "onboarding-confirm",
    "onboarding-finish",
    "onboarding-reopen",
    "onboarding-working-method",
    "onboarding-draft",
    "workspace-parent",
    "workspace-create",
    "workspace-open",
    "workspace-prepare",
    "sync-device-name",
    "sync-key-create",
    "sync-key-update",
    "sync-key-attributes",
    "sync-key-read",
    "sync-capture",
    "migration",
    "attachments",
    "references",
    "presentation",
    "duo-split",
    "duo-open",
    "duo-book",
    "duo-close",
    "duo-restore",
    "duo-menus",
    "duo-verified",
    "workspace-close",
    "workspace-close-inactive",
    "workspace-close-snapshot",
    "workspace-close-submit",
    "workspace-close-shell-ready",
    "workspace-close-dialog",
    "workspace-close-cancel",
    "workspace-close-confirm-dialog",
    "workspace-close-drain",
    "workspace-close-authority",
    "workspace-reopen",
    "conversation",
    "model-refresh",
    "shell-background",
    "shell-background-timeout",
    "native-terminal",
    "native-terminal-timeout",
    "native-result",
    "native-tools",
    "schedule-discovery",
    "schedule-interval-version",
    "schedule-device",
    "schedule-weekly-version",
    "schedule-weekly-zone",
    "schedule-weekly-next",
    "schedule-automatic",
    "schedule-background-selection",
    "schedule-background-checkpoint",
    "schedule-foreground",
    "schedule-background-observe",
    "schedule-background-timeout",
    "schedule-background-ran",
    "schedule-manual",
    "schedule-retained",
    "worker-sign-in",
    "worker-enter",
    "worker-stop",
    "worker-outcome",
    "worker-idle",
    "worker-readback",
    "diagnostics",
    "verify",
    "verification",
    "cleanup",
    "complete",
  ].includes(stage)
    ? stage
    : "verification";
}

function appCheckpoints(container, launchId) {
  try {
    const path = join(container, `.native-ios-smoke-progress-${launchId}`);
    const rows = JSON.parse(regularBytes(path, 4096));
    if (!Array.isArray(rows) || rows.length > 64) return [];
    return rows.flatMap((row) => {
      if (!Array.isArray(row) || row.length !== 2) return [];
      const [stage, time] = row;
      if (
        nativeFailureStage(stage) === "verification" ||
        !Number.isSafeInteger(time) ||
        time <= 0 ||
        time > 8.64e15
      )
        return [];
      return [{ stage, timestamp: new Date(time).toISOString() }];
    });
  } catch {
    return [];
  }
}

export function nativeCleanupError(code) {
  if (code == null) return null;
  return [
    "native.ai.secureStore.locked",
    "native.ai.secureStore.unavailable",
    "native.ai.secureStore.failed",
    "native.ai.secureStore.invalid",
    "native.smoke.cleanupFailed",
  ].includes(code)
    ? code
    : "native.smoke.cleanupFailed";
}

async function resumeSameProcess(execute, simulatorId, pid, signal) {
  // The combined launch tool terminates running apps; this must activate the same process.
  const resumed = await execute(
    "xcrun",
    ["simctl", "launch", simulatorId, BUNDLE],
    { capture: true, signal },
  );
  if (resumed.trim() !== `${BUNDLE}: ${pid}`)
    fail("The smoke app did not resume in the same process.");
}

export function readBackgroundOccurrence(marker, now = Date.now()) {
  const { due, followingDue } = JSON.parse(regularBytes(marker, 256)) ?? {};
  if (
    !Number.isSafeInteger(due) ||
    !Number.isSafeInteger(followingDue) ||
    due <= now ||
    due > now + 20000 ||
    followingDue <= due ||
    followingDue > due + 20000
  )
    fail("Invalid scheduled occurrence for the iOS background check.");
  return { due, followingDue };
}

export function firstBackgroundDue({ due, followingDue }, homeAt) {
  const interval = followingDue - due;
  return (
    due + Math.max(0, Math.floor((homeAt - due) / interval) + 1) * interval
  );
}

export async function enterBackground(
  { apple, container, launchId },
  phase,
  signal,
  setStage,
  pause = delay,
) {
  const marker = join(container, `.native-ios-smoke-background-${launchId}`);
  const generation = () => {
    if (!existsSync(marker)) return null;
    const value = regularBytes(marker, 36).toString();
    if (!UUID.test(value)) fail("Invalid iOS background notification.");
    return value;
  };
  const previous = generation();
  for (let attempt = 0; attempt < 3; attempt++) {
    signal.throwIfAborted();
    setStage(`${phase}-home`);
    await apple.pressHome(signal);
    setStage(`${phase}-wait-background`);
    for (let poll = 0; poll <= 20; poll++) {
      if (poll) await pause(100, undefined, { signal });
      const current = generation();
      if (current && current !== previous) return;
    }
  }
  fail("The smoke app did not confirm entering the background.");
}

async function backgroundActivity(
  { apple, container, runId, launchId, simulatorId, pid, execute },
  signal,
  setStage,
) {
  const marker = join(
    container,
    "Documents",
    `Native iOS ${runId}`,
    "ios-schedule-background.json",
  );
  const deadline = AbortSignal.any([signal, AbortSignal.timeout(60000)]);
  while (!existsSync(marker)) await delay(50, undefined, { signal: deadline });
  const occurrence = readBackgroundOccurrence(marker);
  const transitionDeadline = AbortSignal.any([
    signal,
    AbortSignal.timeout(60000),
  ]);
  await enterBackground(
    { apple, container, launchId },
    "schedule",
    transitionDeadline,
    setStage,
  );
  const due = firstBackgroundDue(occurrence, Date.now());
  setStage("schedule-wait-due");
  await delay(due - Date.now() + 50, undefined, { signal: transitionDeadline });
  setStage("schedule-resume");
  await resumeSameProcess(execute, simulatorId, pid, transitionDeadline);
  savePrivateJson(container, `.native-ios-smoke-resumed-schedule-${launchId}`, {
    due,
  });
  setStage("schedule-resumed");
}

async function backgroundShell(
  provider,
  { apple, container, runId, launchId, simulatorId, pid, execute },
  signal,
  setStage,
) {
  const root = join(container, "Documents", `Native iOS ${runId}`);
  const checkpoint = join(root, "ios-shell-timeout.txt");
  const waitSignal = AbortSignal.any([signal, AbortSignal.timeout(60000)]);
  while (
    !existsSync(checkpoint) ||
    regularBytes(checkpoint, 256).toString() !== "entered\n"
  )
    await delay(50, undefined, { signal: waitSignal });
  await enterBackground(
    { apple, container, launchId },
    "shell",
    waitSignal,
    setStage,
  );
  setStage("shell-history");
  for (;;) {
    waitSignal.throwIfAborted();
    try {
      const saved = await execute(
        "git",
        [
          "--git-dir",
          join(root, ".situate", "history.git"),
          "show",
          "refs/situate/files:ios-shell-timeout.txt",
        ],
        { capture: true, signal: waitSignal },
      );
      if (saved.trim() === "entered") break;
    } catch (error) {
      if (waitSignal.aborted) throw error;
    }
    await delay(100, undefined, { signal: waitSignal });
  }
  setStage("shell-resume");
  await resumeSameProcess(execute, simulatorId, pid, waitSignal);
  savePrivateJson(container, `.native-ios-smoke-resumed-shell-${launchId}`, {
    resumed: true,
  });
  provider.resumeForeground();
  setStage("shell-resumed");
}

export async function launchPhase(
  apple,
  provider,
  {
    container,
    runId,
    simulatorId,
    supervisor,
    phase,
    duo = false,
    shellWorker = false,
    execute = run,
    onTiming,
  },
  signal,
) {
  assertOwned(container, runId);
  const launchId = randomUUID();
  const measure = (stage, operation) =>
    measureSmokeStep(onTiming, stage, operation, { phase });
  const pid = await measure("app-launch", () =>
    apple.launchSmokeApp(
      simulatorId,
      {
        SITUATE_NATIVE_IOS_RUN_ID: runId,
        SITUATE_NATIVE_IOS_LAUNCH_ID: launchId,
        SITUATE_NATIVE_IOS_PHASE: phase,
        ...(duo && { SITUATE_NATIVE_IOS_DUO: "1" }),
        SITUATE_NATIVE_IOS_PROVIDER: provider.url,
        SITUATE_NATIVE_IOS_TOKEN: provider.token,
        SITUATE_NATIVE_IOS_SUPERVISOR: supervisor,
        NO_PROXY: "127.0.0.1",
      },
      signal,
    ),
  );
  const phaseEnded = new AbortController();
  const started = performance.now();
  const transitions = [];
  const setStage = (stage) => {
    const transition = {
      stage,
      elapsedMs: Math.round(performance.now() - started),
    };
    transitions.push(transition);
    smokeTiming(onTiming, { phase, source: "controller", ...transition });
  };
  const running = AbortSignal.any([
    signal,
    phaseEnded.signal,
    AbortSignal.timeout(150000),
  ]);
  const phaseFailure = (code, stage, cause) => {
    const homeButton = stage.endsWith("-home") && cause?.diagnostic;
    if (homeButton)
      smokeTiming(onTiming, {
        phase,
        source: "controller",
        stage,
        status: "failed",
        homeButton,
      });
    return Object.assign(
      new Error("Native iOS smoke phase did not complete.", { cause }),
      {
        code,
        nativeFailure: {
          stage,
          phase,
          runId,
          timedOut:
            cause?.name === "TimeoutError" ||
            cause?.cause?.name === "TimeoutError" ||
            running.reason?.name === "TimeoutError",
          ...(homeButton && { homeButton }),
          ...(phase === "exercise" &&
            provider.fixtureEvidence && {
              fixture: provider.fixtureEvidence(),
            }),
        },
      },
    );
  };
  const reportTask = measure("app-report", async () => {
    const report = await provider.report(launchId, running).catch((cause) => {
      throw phaseFailure("ios-native-report-unavailable", "app-report", cause);
    });
    if (
      !report.passed ||
      report.phase !== phase ||
      report.runId !== runId ||
      report.launchId !== launchId
    )
      throw Object.assign(new Error("Native iOS launch verification failed."), {
        code: "ios-native-report-failed",
        nativeFailure: {
          stage: nativeFailureStage(report.stage),
          cleanupError: nativeCleanupError(report.cleanupError),
          keysDeleted: report.keysDeleted === true,
          phase,
          runId,
          ...(onboardingPhases.includes(phase) && {
            modelLists: report.modelLists,
            providerRequests: report.onboardingRequests,
          }),
          ...(phase === "exercise" &&
            report.fixture && { fixture: report.fixture }),
          ...(sanitizeIpcTrace(report.ipcTrace).length
            ? { ipcTrace: sanitizeIpcTrace(report.ipcTrace) }
            : {}),
        },
      });
    return report;
  });
  const controls = (async () => {
    if (duo) {
      for (const [checkpoint, pose] of [
        ["duo-open", "open"],
        ["duo-book", "half"],
        ["duo-close", "close"],
        ["duo-restore", "open"],
      ]) {
        while (
          !appCheckpoints(container, launchId).some(
            ({ stage }) => stage === checkpoint,
          )
        )
          await delay(100, undefined, { signal: running });
        setStage(checkpoint);
        await execute("duoctl", ["-d", simulatorId, pose], {
          capture: true,
          env: simulatorEnvironment(),
          signal: running,
        });
      }
      return;
    }
    if (phase !== "exercise") return;
    const native = {
      apple,
      container,
      runId,
      launchId,
      simulatorId,
      pid,
      execute,
    };
    if (shellWorker) {
      let stage = "shell-checkpoint";
      try {
        await backgroundShell(provider, native, running, (value) => {
          stage = value;
          setStage(value);
        });
      } catch (cause) {
        throw phaseFailure("ios-native-background-failed", stage, cause);
      }
    }
    let stage = "schedule-checkpoint";
    try {
      await backgroundActivity(native, running, (value) => {
        stage = value;
        setStage(value);
      });
    } catch (cause) {
      throw phaseFailure("ios-native-background-failed", stage, cause);
    }
  })();
  let phaseError, report;
  try {
    [report] = await Promise.all([reportTask, controls]);
  } catch (error) {
    phaseError = error;
    if (
      phase === "exercise" &&
      phaseError.nativeFailure &&
      transitions.length
    ) {
      phaseError.nativeFailure.transitions = transitions;
      phaseError.nativeFailure.elapsedMs = Math.round(
        performance.now() - started,
      );
    }
  } finally {
    phaseEnded.abort();
    await Promise.allSettled([reportTask, controls]);
    if (phase !== "cleanup" && (onTiming || phaseError?.nativeFailure)) {
      const checkpoints = appCheckpoints(container, launchId);
      if (phaseError?.nativeFailure) {
        if (checkpoints.length)
          phaseError.nativeFailure.appStage = checkpoints.at(-1).stage;
        if (phase === "exercise" && !phaseError.nativeFailure.ipcTrace) {
          try {
            const path = join(container, `.native-ios-smoke-ipc-${launchId}`);
            const ipcTrace = sanitizeIpcTrace(
              JSON.parse(regularBytes(path, 8192)),
            );
            if (ipcTrace.length) phaseError.nativeFailure.ipcTrace = ipcTrace;
          } catch {
            // The exercise can fail before the first IPC checkpoint.
          }
        }
      }
      for (const checkpoint of checkpoints)
        smokeTiming(onTiming, { phase, source: "app", ...checkpoint });
    }
    try {
      await measure("app-stop", () =>
        apple.call("stop_app_sim", { bundleId: BUNDLE, simulatorId }),
      );
    } catch (error) {
      if (phaseError?.nativeFailure) phaseError.nativeFailure.stopFailed = true;
      phaseError ??= error;
    }
  }
  if (phaseError) throw phaseError;
  return report;
}

export function smokeInitArgs(paths) {
  return [
    paths.cli,
    "ios",
    "init",
    "--ci",
    "--skip-targets-install",
    "--config",
    JSON.stringify(SMOKE_IDENTITY),
  ];
}
export function smokeFrontendBuildArgs(paths) {
  return [
    "run",
    "build",
    "--workspace",
    "@situate/client",
    "--",
    "--config",
    join(paths.root, "scripts/native-ios-trace-vite.config.mjs"),
  ];
}

export async function prepareSmokeFrontend(
  paths,
  options,
  execute,
  receipt,
  duo,
) {
  const dist = join(paths.app, "dist");
  async function cleanRevision() {
    const status = await execute(
      "git",
      ["status", "--porcelain=v2", "--branch", "--untracked-files=normal"],
      options,
    );
    return status.startsWith("# branch.oid ") && !/^[^#]/m.test(status)
      ? status
      : null;
  }
  function fingerprint(revision) {
    if (!revision) return null;
    assertLocalPath(paths.root, dist);
    if (!existsSync(dist)) return null;
    const hash = createHash("sha256").update(revision);
    for (const name of readdirSync(dist, { recursive: true }).sort()) {
      const file = join(dist, name);
      if (lstatSync(file).isDirectory()) continue;
      const bytes = regularBytes(file, 64 * 1024 * 1024);
      hash.update(JSON.stringify([name, bytes.length])).update(bytes);
    }
    return hash.digest("hex");
  }
  const revision = receipt && (await cleanRevision());
  if (revision && duo && existsSync(receipt)) {
    const expected = regularBytes(receipt, 64).toString();
    if (expected === fingerprint(revision)) return;
  }
  await execute("npm", smokeFrontendBuildArgs(paths), options);
  if (revision && !duo && revision === (await cleanRevision())) {
    const digest = fingerprint(revision);
    if (digest) writeFileSync(receipt, digest, { flag: "wx", mode: 0o600 });
  }
}

export function smokeSessionArgs(
  paths,
  shellPreview = false,
  shellWorker = false,
  duo = false,
) {
  const shell = shellWorker
    ? ",ios-shell-worker-preview"
    : shellPreview
      ? ",ios-shell-preview"
      : "";
  return [
    paths.cli,
    "ios",
    "dev",
    "--open",
    "--no-watch",
    "--no-dev-server",
    "--no-dev-server-wait",
    "--features",
    `native-smoke,custom-protocol${shell}`,
    "--config",
    JSON.stringify({
      ...SMOKE_IDENTITY,
      ...((shellWorker || duo) && {
        bundle: { iOS: { minimumSystemVersion: "26.0" } },
      }),
      build: { beforeDevCommand: "", devUrl: null, beforeBuildCommand: "" },
    }),
  ];
}

export function shellProjectSpec(source, paths, kit, worker = false) {
  if (worker)
    return workerProjectSpec(source, paths, kit, { bundleId: BUNDLE });
  const { resources, frameworks } = shellKitInputs(paths.root, kit);
  const inject = (anchor, entries) => {
    if (source.split(anchor).length !== 2)
      fail("Unexpected iOS shell bundle settings.");
    source = source.replace(anchor, `${entries.join("\n")}\n${anchor}`);
  };
  inject(
    "      - path: ../../PrivacyInfo.xcprivacy",
    resources.map(
      (path) =>
        `      - path: ${JSON.stringify(path)}\n        buildPhase: resources`,
    ),
  );
  inject(
    "      - sdk: CoreGraphics.framework",
    frameworks.map(
      (path) =>
        `      - framework: ${JSON.stringify(path)}\n        embed: true\n        link: false`,
    ),
  );
  return source;
}

export function smokeProjectSpec(source, paths, shellKit, shellWorker = false) {
  for (const key of ["bundleIdPrefix", "PRODUCT_BUNDLE_IDENTIFIER"]) {
    const pattern = new RegExp("^( +)" + key + ":[^\\r\\n]*$", "gm");
    if ([...source.matchAll(pattern)].length !== 1)
      fail("Unexpected generated iOS bundle settings.");
    source = source.replace(pattern, "$1" + key + ': "' + BUNDLE + '"');
  }
  source = prepareProjectSpec(source, paths);
  source = source.replace(
    /^ {6}- path: Externals$/m,
    "      - path: ../../../../scripts/native-ios-background.m\n$&",
  );
  if (shellKit) source = shellProjectSpec(source, paths, shellKit, shellWorker);
  const signing =
    /^([ \t]+)"?CODE_SIGNING_ALLOWED\[sdk=iphonesimulator\*\]"?:[^\r\n]*$/gm;
  if ([...source.matchAll(signing)].length !== 1)
    fail("Unexpected generated iOS simulator signing settings.");
  return source.replace(
    signing,
    '$1"CODE_SIGNING_ALLOWED[sdk=iphonesimulator*]": YES',
  );
}
export async function buildSmokeApp(
  apple,
  simulatorId,
  products,
  onTiming,
  duo = false,
) {
  const selected = requireSimulator(
    await apple.call("list_sims", { enabled: true }),
    simulatorId,
  );
  if (selected.state === "Shutdown")
    await measureSmokeStep(onTiming, "simulator-boot", () =>
      apple.call("boot_sim", { simulatorId }),
    );
  await measureSmokeStep(onTiming, "xcode-build", () =>
    apple.call("build_sim", {
      extraArgs: [
        "CODE_SIGNING_ALLOWED=YES",
        "CODE_SIGNING_REQUIRED=YES",
        "CODE_SIGN_IDENTITY=-",
        "AD_HOC_CODE_SIGNING_ALLOWED=YES",
        "CODE_SIGN_STYLE=Manual",
        "DEVELOPMENT_TEAM=",
        "CARGO_PROFILE_DEV_DEBUG=0",
        // Match the worker's deployment target so Cargo can reuse native dependencies.
        ...(duo ? ["IPHONEOS_DEPLOYMENT_TARGET=26.0"] : []),
        `CONFIGURATION_BUILD_DIR=${products}`,
      ],
    }),
  );
  return join(products, `${SMOKE_IDENTITY.productName}.app`);
}
export function releaseSmokeSession({
  cleanupFailed,
  reserved,
  reservation,
  unlock,
  runId,
  simulatorId,
}) {
  let failure;
  try {
    if (cleanupFailed) {
      const error = new Error("Owned iOS smoke cleanup could not be verified.");
      Object.assign(error, {
        code: "ios-cleanup-unverified",
        runId,
        simulatorId,
      });
      throw error;
    }
    if (reserved) rmSync(reservation, { recursive: true });
  } catch (error) {
    failure = error;
  } finally {
    try {
      unlock();
    } catch (error) {
      error.projectSessionReleased = false;
      failure = error;
    }
  }
  if (failure) throw failure;
}

export function coordinationStep(
  paths,
  simulatorId,
  environment = process.env,
) {
  if (!coordinated(paths.root, environment)) return "worktree";
  if (environment.SITUATE_COORDINATED_IOS_SIMULATOR !== simulatorId)
    return `ios-simulator:${simulatorId}`;
  return environment.SITUATE_NATIVE_IOS_BUILD_HELD === paths.id
    ? null
    : "build";
}

export function smokeCoordinationEnvironment(
  paths,
  resource,
  environment = process.env,
) {
  const child = { ...environment };
  if (resource === "build") child.SITUATE_NATIVE_IOS_BUILD_HELD = paths.id;
  else delete child.SITUATE_NATIVE_IOS_BUILD_HELD;
  return child;
}

export function simulatorContainers(simulatorId) {
  return join(
    realpathSync(userInfo().homedir),
    "Library/Developer/CoreSimulator/Devices",
    simulatorId,
    "data/Containers",
  );
}

function simulatorEnvironment() {
  return { ...isolatedEnvironment(process.env), HOME: userInfo().homedir };
}

function legacyReservation(simulatorId) {
  return join(tmpdir(), `situate-native-ios-${simulatorId}.lock`);
}

async function enrollSimulator(simulatorId, signal) {
  const previous = registeredSimulator();
  if (previous === simulatorId) return;
  if (previous)
    fail("A different iOS simulator is already registered for this account.");
  const apple = new AppleTools(simulatorEnvironment(), signal);
  try {
    await apple.initialize();
    requireSimulator(
      await apple.call("list_sims", { enabled: true }),
      simulatorId,
    );
    if (existsSync(legacyReservation(simulatorId)))
      fail(
        "The selected iOS simulator has an unresolved legacy smoke reservation.",
      );
    requireEmptySimulator(
      await inspectContainers(simulatorContainers(simulatorId)),
    );
    registerSimulator(simulatorId);
  } finally {
    await apple.close();
  }
}

async function waitForSimulatorBoot(apple, simulatorId, signal) {
  const list = async () =>
    requireSimulator(
      await apple.call("list_sims", { enabled: true }),
      simulatorId,
      ["Booted", "Booting", "Shutdown"],
    );
  let device = await list();
  if (device.state === "Shutdown")
    await apple.call("boot_sim", { simulatorId });
  const deadline = AbortSignal.any([signal, AbortSignal.timeout(60000)]);
  while (device.state !== "Booted") {
    await delay(500, undefined, { signal: deadline });
    device = await list();
  }
}

export async function prepareManagedSimulator({
  apple,
  simulatorId,
  journal,
  inspect,
  execute,
  environment,
  signal,
}) {
  try {
    await recoverSimulator({
      journal,
      inspect,
      async clearKeys(previous, container) {
        await waitForSimulatorBoot(apple, simulatorId, signal);
        const provider = await startProvider(
          previous.runId,
          previous.supervisor,
          false,
          false,
        );
        try {
          provider.startPhase("cleanup");
          // Launch uses --terminate-running-process, including after an interrupted controller.
          const report = await launchPhase(
            apple,
            provider,
            {
              container,
              runId: previous.runId,
              simulatorId,
              supervisor: previous.supervisor,
              phase: "cleanup",
            },
            signal,
          );
          if (!report.keysDeleted)
            fail("The previous test keys could not be verified as deleted.");
        } finally {
          await provider.close();
        }
      },
      async uninstall() {
        await waitForSimulatorBoot(apple, simulatorId, signal);
        // XcodeBuildMCP does not expose an uninstall operation.
        await execute(
          "/usr/bin/xcrun",
          ["simctl", "uninstall", simulatorId, BUNDLE],
          {
            env: environment,
            signal,
            capture: true,
          },
        );
      },
    });
  } catch (error) {
    if (error.code === "ios-managed-simulator") throw error;
    throw Object.assign(
      new Error(
        "The previous iOS smoke run could not be cleaned. The run journal was retained.",
      ),
      {
        code: "ios-managed-simulator",
        nativeFailure: error.nativeFailure,
        diagnostic: error.diagnostic,
      },
    );
  }
}

function rejectPhaseEvidence(phase, report) {
  throw Object.assign(
    new Error("Native iOS phase evidence did not match the journey."),
    {
      code: "ios-native-evidence-failed",
      nativeFailure: {
        phase,
        runId: report.runId,
        providerRequests: report.providerRequests,
        onboardingRequests: report.onboardingRequests,
        modelLists: report.modelLists,
        dispatchCounts: report.dispatchCounts,
        keysDeleted: report.keysDeleted === true,
        deletedKeys: Number.isSafeInteger(report.deletedKeys)
          ? report.deletedKeys
          : null,
      },
    },
  );
}

export async function nativeIos(
  paths,
  {
    simulatorId,
    signal,
    shellKit,
    shellWorker = false,
    duo = false,
    timeoutMs = smokeTimeoutMs(),
    execute = run,
    appleFactory = (environment, signal) => new AppleTools(environment, signal),
    onTiming,
  },
) {
  simulatorId = validateSimulator(simulatorId);
  if (process.env.SITUATE_COORDINATED_IOS_SIMULATOR !== simulatorId)
    fail("The iOS simulator must be claimed before running the native test.");
  if (shellWorker && !shellKit) fail("The shell worker requires --shell-kit.");
  const environment = simulatorEnvironment();
  const managed = registeredSimulator() === simulatorId;
  const journal = managed ? simulatorJournal(simulatorId) : null;
  const measure = (stage, operation) =>
    measureSmokeStep(onTiming, stage, operation);
  const { env } = await measure("prerequisites", () =>
    checkPrerequisites(paths, { environment, execute, signal }),
  );
  const unlock = acquireSession(paths, false, () => {
    throw Object.assign(new Error("The guarded iOS build lock remains."), {
      code: "ios-build-lock-retained",
    });
  });
  const runId = randomUUID();
  const reservation = legacyReservation(simulatorId);
  let runRecord;
  let controllerStage = "prepare-simulator";
  let reserved = false,
    apple,
    session,
    provider,
    container,
    supervisor,
    products,
    installed = false,
    completed = false;
  const sessionController = new AbortController();
  let sessionEnded = false,
    sessionFailure,
    firstFailure,
    result;
  const inspect = () =>
    inspectContainers(simulatorContainers(simulatorId), execute);
  const appOptions = { cwd: paths.app, env, signal, capture: true };
  const profile = {
    profile: `native-ios-${runId}`,
    createIfNotExists: true,
    persist: false,
  };
  const simulatorDefaults = { simulatorId, bundleId: BUNDLE };
  async function connectApple(leaseSignal) {
    apple = appleFactory(environment, leaseSignal);
    await apple.initialize();
    await apple.call("session_show_defaults");
    await apple.call("session_set_defaults", {
      ...profile,
      ...simulatorDefaults,
    });
    checkDefaults(await apple.call("session_show_defaults"), simulatorDefaults);
  }
  try {
    if (managed) {
      if (existsSync(reservation))
        fail(
          "The selected iOS simulator has an unresolved legacy smoke reservation.",
        );
    } else {
      mkdirSync(reservation, { mode: 0o700 });
      reserved = true;
    }
    await connectApple(signal);
    const selected = requireSimulator(
      await apple.call("list_sims", { enabled: true }),
      simulatorId,
      managed ? ["Booted", "Booting", "Shutdown"] : undefined,
    );
    if (duo && !selected.name?.includes("iPhone Duo"))
      fail("--duo requires an iPhone Duo simulator.");
    if (selected.state === "Booting")
      await waitForSimulatorBoot(apple, simulatorId, signal);
    if (journal)
      await prepareManagedSimulator({
        apple,
        simulatorId,
        journal,
        inspect,
        execute,
        environment,
        signal,
      });
    else requireEmptySimulator(await inspect());
    controllerStage = "prepare-project";
    assertLocalPath(paths.root, paths.apple);
    if (!existsSync(join(paths.apple, "project.yml")))
      await measure("tauri-project-init", () =>
        execute(process.execPath, smokeInitArgs(paths), appOptions),
      );
    await measure("frontend-build", () =>
      prepareSmokeFrontend(
        paths,
        { cwd: paths.root, env, signal, capture: true },
        execute,
        shellWorker || duo
          ? process.env.SITUATE_IOS_FRONTEND_RECEIPT
          : undefined,
        duo,
      ),
    );
    supervisor = createHash("sha256")
      .update(
        regularBytes(
          join(paths.app, "dist/executor-supervisor.js"),
          8 * 1024 * 1024,
        ),
      )
      .digest("hex");
    const spec = join(paths.apple, "project.native-smoke.yml");
    assertLocalPath(paths.root, spec);
    writeFileSync(
      spec,
      smokeProjectSpec(
        regularBytes(join(paths.apple, "project.yml")).toString(),
        paths,
        shellKit,
        shellWorker,
      ),
    );
    await measure("xcode-project-generate", () =>
      execute("xcodegen", ["generate", "--spec", spec], appOptions),
    );
    syncAppIcons(paths);
    const optionsFile = join(paths.apple, ".tauri/cli-options-server.json");
    const before = existsSync(optionsFile)
      ? regularBytes(optionsFile, 4096).toString()
      : "";
    session = runChild(
      process.execPath,
      smokeSessionArgs(paths, !!shellKit, shellWorker, duo),
      {
        cwd: paths.app,
        env,
        signal: sessionController.signal,
        timeoutMs,
      },
    )
      .catch((error) => {
        sessionFailure = error;
      })
      .finally(() => {
        sessionEnded = true;
      });
    await measure("tauri-build-session", () =>
      cliReady(optionsFile, before, () => sessionEnded, signal),
    );
    const defaults = {
      projectPath: join(paths.apple, "situate-client.xcodeproj"),
      scheme: "situate-client_iOS",
      configuration: "debug",
      ...simulatorDefaults,
      derivedDataPath: join(paths.output, "native-smoke-derived-data"),
    };
    assertLocalPath(paths.root, defaults.projectPath);
    assertLocalPath(paths.root, defaults.derivedDataPath);
    mkdirSync(defaults.derivedDataPath, { recursive: true });
    await apple.call("session_set_defaults", {
      ...defaults,
      ...profile,
      env: {},
      extraArgs: [],
      preferXcodebuild: true,
    });
    checkDefaults(await apple.call("session_show_defaults"), defaults);
    // Reserve a fresh output directory so only this build's bundle can be installed.
    controllerStage = "build-app";
    products = mkdtempSync(join(paths.output, "native-smoke-products-"));
    const appPath = await buildSmokeApp(
      apple,
      simulatorId,
      products,
      onTiming,
      duo,
    );
    assertLocalPath(paths.root, appPath);
    if (!existsSync(appPath) || !lstatSync(appPath).isDirectory())
      fail("The iOS smoke bundle is missing from the reserved build output.");
    const bundle = toolData(await apple.call("get_app_bundle_id", { appPath }));
    if (bundle.bundleId !== BUNDLE)
      fail("The built artifact is not the isolated smoke app.");
    requireEmptySimulator(await inspect());
    if (journal) {
      const plist = join(appPath, "Info.plist");
      regularBytes(plist, 128 * 1024);
      const executable = await execute(
        "/usr/bin/plutil",
        ["-extract", "CFBundleExecutable", "raw", "-o", "-", plist],
        appOptions,
      );
      runRecord = {
        version: 1,
        simulatorId,
        bundleId: BUNDLE,
        runId,
        supervisor,
        artifact: fingerprintApp(appPath, executable),
        phase: "installing",
        containers: null,
      };
      journal.write(runRecord);
    }
    if (duo) {
      await measure("duo-cover", () =>
        execute("duoctl", ["-d", simulatorId, "close"], {
          capture: true,
          env: environment,
          signal,
        }),
      );
    }
    controllerStage = "install-app";
    await measure("app-install", () =>
      apple.call("install_app_sim", { appPath, simulatorId }),
    );
    installed = true;
    const containers = await inspect();
    const identities = identifyContainers(containers);
    if (runRecord) verifyInstalledApp(containers.bundle[0], runRecord.artifact);
    container = containers.data[0];
    claimContainer(container, runId);
    if (journal)
      journal.write({ ...runRecord, phase: "running", containers: identities });
    provider = await startProvider(runId, supervisor, !!shellKit, shellWorker);
    let onboarding;
    for (const phase of onboardingPhases) {
      controllerStage = phase;
      provider.startPhase(phase);
      onboarding = await launchPhase(
        apple,
        provider,
        { container, runId, simulatorId, supervisor, phase, onTiming },
        signal,
      );
      if (
        onboarding.providerRequests !== 0 ||
        onboarding.modelLists !== (phase === "guided" ? 2 : 1) ||
        (phase === "guided"
          ? onboarding.onboardingRequests < 5
          : onboarding.onboardingRequests !== (phase === "resume" ? 2 : 1))
      )
        rejectPhaseEvidence(phase, onboarding);
    }
    let previousRequests;
    for (const phase of ["exercise", "reopen"]) {
      controllerStage = phase;
      provider.startPhase(phase);
      const report = await launchPhase(
        apple,
        provider,
        {
          container,
          runId,
          simulatorId,
          supervisor,
          phase,
          duo: duo && phase === "reopen",
          shellWorker,
          execute,
          onTiming,
        },
        signal,
      );
      const requests = shellWorker ? 8 : shellKit ? 7 : 4;
      if (
        report.modelLists !== onboarding.modelLists + 1 ||
        report.onboardingRequests !== onboarding.onboardingRequests ||
        report.providerRequests !== requests ||
        Object.entries({
          main: requests,
          title: 0,
          comment: 0,
          compaction: 0,
        }).some(([kind, count]) => report.dispatchCounts?.[kind] !== count) ||
        (phase === "reopen" &&
          (!report.keysDeleted ||
            report.deletedKeys < 2 ||
            report.providerRequests !== previousRequests))
      )
        rejectPhaseEvidence(phase, report);
      previousRequests = report.providerRequests;
    }
    if (journal)
      journal.write({
        ...runRecord,
        phase: "keys-cleared",
        containers: identities,
      });
    completed = true;
    result = {
      runId,
      passed: true,
      qualification: "debug",
      launches: onboardingPhases.length + 2,
      supervisorSha256: supervisor,
      providerRequests: previousRequests,
      onboarding: {
        modelLists: onboarding.modelLists,
        providerRequests: onboarding.onboardingRequests,
      },
      keysDeleted: true,
    };
  } catch (error) {
    firstFailure = error;
    firstFailure.nativeFailure ??= {
      stage: controllerStage,
      runId,
      timedOut: signal.aborted && signal.reason?.name === "TimeoutError",
      ...(controllerStage === "exercise" &&
        provider && {
          fixture: provider.fixtureEvidence(),
        }),
    };
  } finally {
    let cleanupFailed = false,
      cleanupComplete = false;
    try {
      if (
        !managed &&
        installed &&
        container &&
        provider &&
        !completed &&
        apple
      ) {
        try {
          assertOwned(container, runId);
          if (signal.aborted || apple.ended || apple.closing) {
            await apple.close();
            await connectApple(AbortSignal.timeout(30000));
          }
          try {
            await apple.call("stop_app_sim", { bundleId: BUNDLE, simulatorId });
          } catch {
            /* The fresh launch identity below must still prove cleanup. */
          }
          provider.startPhase("cleanup");
          const report = await launchPhase(
            apple,
            provider,
            {
              container,
              runId,
              simulatorId,
              supervisor,
              phase: "cleanup",
              onTiming,
            },
            AbortSignal.timeout(30000),
          );
          if (!report.keysDeleted) cleanupFailed = true;
        } catch {
          cleanupFailed = true;
        }
      }
      try {
        await provider?.close();
      } catch {
        cleanupFailed = true;
      }
      try {
        await apple?.close();
      } catch {
        cleanupFailed = true;
      }
      sessionController.abort();
      await session;
      if (sessionFailure?.cleanupUnsafe) cleanupFailed = true;
      if (products && !cleanupFailed) {
        try {
          rmSync(products, { recursive: true, force: true });
        } catch (error) {
          firstFailure ??= error;
        }
      }
      cleanupComplete = true;
    } finally {
      try {
        if (managed && (cleanupFailed || !cleanupComplete))
          firstFailure = Object.assign(
            new Error(
              "The iOS smoke processes did not settle cleanly. The run journal was retained.",
            ),
            {
              code: "ios-managed-simulator",
              diagnostic: firstFailure?.diagnostic,
              nativeFailure: firstFailure?.nativeFailure,
            },
          );
        releaseSmokeSession({
          cleanupFailed: !managed && (cleanupFailed || !cleanupComplete),
          reserved,
          reservation,
          unlock,
          runId,
          simulatorId,
        });
      } catch (error) {
        if (firstFailure?.diagnostic)
          error.diagnostic = firstFailure.diagnostic;
        if (firstFailure?.nativeFailure)
          error.nativeFailure = firstFailure.nativeFailure;
        firstFailure = error;
      }
    }
  }
  if (firstFailure) throw firstFailure;
  return result;
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
) {
  const controller = new AbortController();
  const stop = () =>
    controller.abort(new Error("Native iOS smoke interrupted."));
  process.on("SIGINT", stop);
  process.on("SIGTERM", stop);
  try {
    const { values } = parseArgs({
      options: {
        "simulator-id": { type: "string" },
        "register-simulator": { type: "string" },
        "shell-kit": { type: "string" },
        "shell-worker": { type: "boolean" },
        duo: { type: "boolean" },
        timeout: { type: "string" },
        help: { type: "boolean" },
      },
    });
    if (values.help)
      console.log(
        "Usage: node client/scripts/test-native-ios.mjs [--simulator-id UUID] [--timeout SECONDS] [--duo] [--shell-kit DIRECTORY [--shell-worker]]\n       node client/scripts/test-native-ios.mjs --register-simulator UUID\n\nRegister one dedicated iOS simulator for repeated runs. An explicit unregistered simulator must have no existing smoke app or data container. Use --duo with duoctl on PATH for an iPhone Duo fold cycle. A shell kit adds agent shell checks; --shell-worker requires iOS 26 or newer.",
      );
    else {
      const registering = values["register-simulator"] !== undefined;
      if (registering && Object.keys(values).length !== 1)
        fail("Use --register-simulator without other options.");
      const id = registering
        ? values["register-simulator"]
        : (values["simulator-id"] ?? registeredSimulator());
      if (id === null)
        throw Object.assign(
          new Error(
            "Register a dedicated simulator with --register-simulator UUID, or pass --simulator-id UUID for a fresh simulator.",
          ),
          { code: "ios-managed-simulator" },
        );
      const simulatorId = validateSimulator(id);
      const timeoutMs = smokeTimeoutMs(values.timeout);
      const paths = sessionPaths(
        fileURLToPath(new URL("../", import.meta.url)),
      );
      const resource = registering
        ? process.env.SITUATE_COORDINATED_IOS_SIMULATOR === simulatorId
          ? null
          : `ios-simulator:${simulatorId}`
        : coordinationStep(paths, simulatorId);
      if (resource)
        process.exitCode = await runCoordinated({
          directory: paths.root,
          resource,
          environment: smokeCoordinationEnvironment(paths, resource),
          command: process.execPath,
          args: [fileURLToPath(import.meta.url), ...process.argv.slice(2)],
          signal: controller.signal,
        });
      else if (registering) {
        await enrollSimulator(
          simulatorId,
          AbortSignal.any([controller.signal, AbortSignal.timeout(30000)]),
        );
        console.log(JSON.stringify({ simulatorId, registered: true }));
      } else
        console.log(
          JSON.stringify(
            await nativeIos(paths, {
              simulatorId,
              shellKit: values["shell-kit"],
              shellWorker: values["shell-worker"],
              duo: values.duo,
              timeoutMs,
              onTiming: (event) => console.error(JSON.stringify(event)),
              signal: AbortSignal.any([
                controller.signal,
                AbortSignal.timeout(timeoutMs),
              ]),
            }),
          ),
        );
    }
  } catch (error) {
    if (error.code === "ios-managed-simulator")
      console.error(
        JSON.stringify({
          passed: false,
          qualification: "not-established",
          code: error.code,
          message: error.message,
          apple: error.diagnostic,
          nativeFailure: error.nativeFailure,
        }),
      );
    else if (error.diagnostic || error.code === "ios-build-lock-retained")
      console.error(
        JSON.stringify({
          passed: false,
          qualification: "not-established",
          code: error.code,
          projectSessionReleased:
            error.projectSessionReleased ??
            error.code !== "ios-build-lock-retained",
          apple: error.diagnostic,
          nativeFailure: error.nativeFailure,
        }),
      );
    else if (error.code === "ios-cleanup-unverified")
      console.error(
        JSON.stringify({
          passed: false,
          stage: "cleanup",
          qualification: "not-established",
          projectSessionReleased: true,
          simulatorReservationRetained: error.simulatorId,
          runId: error.runId,
          nativeFailure: error.nativeFailure,
        }),
      );
    else if (error.nativeFailure)
      console.error(
        JSON.stringify({
          passed: false,
          qualification: "not-established",
          code: error.code,
          ...error.nativeFailure,
        }),
      );
    else
      console.error(
        "Native iOS smoke failed; no native qualification was established.",
      );
    process.exitCode = 1;
  } finally {
    process.removeListener("SIGINT", stop);
    process.removeListener("SIGTERM", stop);
  }
}
