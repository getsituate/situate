import { createPluginModule } from "./module-source";
import { createInvocationContext, declaredErrorCode } from "./host";
import { serviceError } from "./protocols/errors";
import { checkDiagnosticCodes } from "./executor-error-codes";
import { validateToolDescriptors } from "./contributions";
import { runCheckScript } from "./executor-check-script";
import type { ExecutorCommand, ExecutorEvent } from "./executor-protocol";
import type { PluginServiceContributions, PluginToolDescriptor } from "./types";
import type { CheckBindings } from "./public-api";

const publicErrors = new Set<string>(checkDiagnosticCodes);

function publicError(value: unknown, fallback: string) {
  const message =
    value instanceof Error
      ? Object.getOwnPropertyDescriptor(value, "message")?.value
      : value;
  return typeof message === "string" && publicErrors.has(message)
    ? message
    : fallback;
}

export function startExecutorWorker(port: {
  send(event: ExecutorEvent): void;
  receive(handler: (command: ExecutorCommand) => void): void;
}): void {
  let generation: number | undefined;
  let definitions: PluginServiceContributions | undefined;
  const errorCodes = new Set<string>();
  let sequence = 0;
  let skills: readonly Readonly<{ path: string; text: string }>[] = [];
  const invocations = new Map<string, AbortController>();
  const replies = new Map<
    string,
    {
      invocationId: string;
      resolve(value: unknown): void;
      reject(error: Error): void;
    }
  >();
  const send = (event: ExecutorEvent) => port.send(event);
  function descriptors(): PluginToolDescriptor[] {
    return (definitions?.tools ?? []).map(
      ({ name, description, parameters }) => ({
        name,
        description,
        parameters,
      }),
    );
  }
  async function invoke(command: Extract<ExecutorCommand, { type: "invoke" }>) {
    const { invocationId } = command;
    if (!definitions || invocations.has(invocationId)) return;
    const controller = new AbortController();
    const hostFailures = new WeakMap<
      Error,
      { requestId: string; error: string }
    >();
    let pending = 0;
    invocations.set(invocationId, controller);
    const context = createInvocationContext(
      invocationId,
      controller.signal,
      (request) => {
        if (!invocations.has(invocationId))
          return Promise.reject(new Error("native.plugins.unavailable"));
        if (pending >= 128)
          return Promise.reject(serviceError("native.plugins.networkLimit"));
        pending++;
        const requestId = String(++sequence);
        return new Promise<unknown>((resolve, reject) => {
          replies.set(requestId, {
            invocationId,
            resolve,
            reject(failure) {
              hostFailures.set(failure, { requestId, error: failure.message });
              reject(failure);
            },
          });
          send({
            type: "host",
            generation: command.generation,
            invocationId,
            requestId,
            request,
          });
        }).finally(() => {
          pending--;
          replies.delete(requestId);
        });
      },
      (value) => {
        if (invocations.has(invocationId))
          send({
            type: "progress",
            generation: command.generation,
            invocationId,
            value,
          });
      },
      errorCodes,
    );
    const invokeTool = async (name: string, args: unknown) => {
      const tool = definitions!.tools?.find((tool) => tool.name === name);
      if (!tool) throw new Error("plugins.invalidContributions");
      return tool.execute(args, context);
    };
    const invokeExport = async (name: string, args: unknown) => {
      if (!Object.hasOwn(definitions!.exports ?? {}, name))
        throw new Error("plugins.invalidContributions");
      return definitions!.exports![name](args, context);
    };
    try {
      const run =
        command.kind === "check"
          ? runCheckScript(command.script ?? "", {
              plugin: {
                tools: descriptors(),
                skills,
                skill(path: string) {
                  const found = skills.find((skill) => skill.path === path);
                  if (!found) throw new Error("plugins.moduleNotFound");
                  return found.text;
                },
                invokeTool,
                invokeExport,
              } satisfies CheckBindings["plugin"],
              host: context,
            })
          : command.kind === "tool"
            ? invokeTool(command.name, command.args)
            : invokeExport(command.name, command.args);
      const result = await Promise.race([
        run,
        new Promise<never>((_, reject) => {
          controller.signal.addEventListener(
            "abort",
            () => reject(new Error("native.plugins.hostCancelled")),
            { once: true },
          );
        }),
      ]);
      send({
        type: "result",
        generation: command.generation,
        invocationId,
        result,
      });
    } catch (cause) {
      const hostFailure =
        cause instanceof Error ? hostFailures.get(cause) : undefined;
      const pluginCode = declaredErrorCode(cause);
      send({
        type: "error",
        generation: command.generation,
        invocationId,
        error: pluginCode
          ? "native.plugins.hostFailed"
          : (hostFailure?.error ??
            publicError(cause, "native.plugins.hostFailed")),
        ...(hostFailure && { failedRequestId: hostFailure.requestId }),
        ...(pluginCode && { pluginCode }),
      });
    } finally {
      invocations.delete(invocationId);
      controller.abort();
      for (const [id, pending] of replies) {
        if (pending.invocationId !== invocationId) continue;
        replies.delete(id);
        pending.reject(new Error("native.plugins.unavailable"));
      }
    }
  }
  port.receive((command) => {
    if (command.type === "load") {
      if (generation !== undefined) return;
      generation = command.generation;
      skills = Object.freeze(
        command.source.skills.map((skill) =>
          Object.freeze({ path: skill.path, text: skill.text }),
        ),
      );
      void (async () => {
        try {
          if (command.source.serviceEntry === null) definitions = {};
          else {
            const graph = createPluginModule(command.source, "service");
            const module = await import(/* @vite-ignore */ graph.url);
            if (typeof module.default !== "function")
              throw new Error("plugins.invalidContributions");
            definitions = await module.default(
              Object.freeze({
                pluginId: command.pluginId,
                scheduling: command.scheduling === true,
                pluginErrors: true,
              }),
            );
          }
          validateService(definitions);
          for (const code of definitions.errorCodes ?? []) errorCodes.add(code);
          send({
            type: "ready",
            generation: command.generation,
            tools: descriptors(),
            exports: Object.keys(definitions!.exports ?? {}),
            ...(errorCodes.size ? { errorCodes: [...errorCodes] } : {}),
            ...(definitions?.schedules
              ? { schedules: definitions.schedules }
              : {}),
          });
        } catch (cause) {
          send({
            type: "error",
            generation: command.generation,
            error: publicError(cause, "plugins.checkFailed"),
          });
        }
      })();
      return;
    }
    if (command.generation !== generation) return;
    if (command.type === "invoke") void invoke(command);
    if (command.type === "abort")
      invocations.get(command.invocationId)?.abort();
    if (command.type === "hostReply") {
      const pending = replies.get(command.requestId);
      if (!pending || pending.invocationId !== command.invocationId) return;
      replies.delete(command.requestId);
      if (command.error !== undefined) {
        const failure = command.outcome
          ? serviceError(command.error, command.outcome)
          : new Error(command.error);
        if (command.dependencyChain)
          Object.assign(failure, { dependencyChain: command.dependencyChain });
        pending.reject(failure);
      } else pending.resolve(command.result);
    }
  });
}

function validateService(
  value: unknown,
): asserts value is PluginServiceContributions {
  if (!value || typeof value !== "object" || Array.isArray(value))
    throw new Error("plugins.invalidContributions");
  const service = value as PluginServiceContributions;
  if (
    Object.keys(value).some(
      (key) => !["tools", "exports", "schedules", "errorCodes"].includes(key),
    ) ||
    (service.schedules !== undefined && !Array.isArray(service.schedules))
  )
    throw new Error("plugins.invalidContributions");
  const codes = service.errorCodes;
  if (
    codes !== undefined &&
    (!Array.isArray(codes) ||
      codes.length > 64 ||
      new Set(codes).size !== codes.length ||
      codes.some(
        (code) =>
          typeof code !== "string" ||
          !/^[a-zA-Z][a-zA-Z0-9_-]{0,63}$/.test(code),
      ))
  )
    throw new Error("plugins.invalidContributions");
  const names = new Set<string>();
  if (service.tools !== undefined && !Array.isArray(service.tools))
    throw new Error("plugins.invalidContributions");
  for (const tool of service.tools ?? []) {
    if (
      !tool ||
      typeof tool.name !== "string" ||
      !/^[a-zA-Z0-9_-]{1,40}$/.test(tool.name) ||
      names.has(tool.name) ||
      typeof tool.description !== "string" ||
      typeof tool.execute !== "function" ||
      !tool.parameters ||
      typeof tool.parameters !== "object" ||
      Array.isArray(tool.parameters) ||
      tool.parameters.type !== "object"
    )
      throw new Error("plugins.invalidContributions");
    names.add(tool.name);
  }
  if (
    service.exports !== undefined &&
    (!service.exports ||
      typeof service.exports !== "object" ||
      Array.isArray(service.exports) ||
      Object.values(service.exports).some((fn) => typeof fn !== "function"))
  )
    throw new Error("plugins.invalidContributions");
  validateToolDescriptors(
    (service.tools ?? []).map(({ name, description, parameters }) => ({
      name,
      description,
      parameters,
    })),
    new Set(),
  );
}
