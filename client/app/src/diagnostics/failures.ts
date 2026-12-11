import type { App } from "vue";
import { captureIncident } from "../errors/runtime";
import { diagnosticsFor } from "./index";
import type { Context } from "./contract";
import type { Producer } from "./producer";

type Boundary = "vue" | "view" | "script" | "resource" | "promise";
interface ScriptEvidence {
  error_code?: "resize_observer_deferred" | "script_details_unavailable";
  script_line?: number;
  script_column?: number;
}
const isError = (
  Error as ErrorConstructor & { isError?(value: unknown): value is Error }
).isError;

function errorType(failure: unknown) {
  if (typeof failure === "string") return "string";
  // The native brand check rejects proxies before any prototype lookup.
  if (!isError?.(failure)) return undefined;
  switch (Object.getPrototypeOf(failure)) {
    case TypeError.prototype:
      return "type_error";
    case ReferenceError.prototype:
      return "reference_error";
    case SyntaxError.prototype:
      return "syntax_error";
    default:
      return "error";
  }
}

const validPosition = (value: number) =>
  Number.isInteger(value) && value >= 1 && value <= 10_000_000;

export function scriptEvidence(
  event: Pick<
    ErrorEvent,
    "isTrusted" | "error" | "lineno" | "colno" | "message" | "filename"
  >,
  entryUrl?: string,
): ScriptEvidence {
  if (!event.isTrusted) return {};
  if (event.error == null && event.lineno === 0 && event.colno === 0) {
    if (
      event.message ===
      "ResizeObserver loop completed with undelivered notifications."
    )
      return { error_code: "resize_observer_deferred" };
    if (event.message === "Script error." && !event.filename)
      return { error_code: "script_details_unavailable" };
  }
  if (entryUrl && event.filename === entryUrl && validPosition(event.lineno))
    return {
      script_line: event.lineno,
      ...(validPosition(event.colno) ? { script_column: event.colno } : {}),
    };
  return {};
}

export function createFailureReporter(
  producerFor: (scope?: string) => Producer = diagnosticsFor,
) {
  const seen = new Set<object>();
  let clearing = false;
  let reporting = false;

  return (
    boundary: Boundary,
    failure: unknown,
    scope?: string,
    context?: Context,
    script?: ScriptEvidence,
  ): void => {
    if (reporting) return;
    reporting = true;
    try {
      // Coalesce overlapping callbacks for the same object in one turn.
      if (
        (typeof failure === "object" && failure !== null) ||
        typeof failure === "function"
      ) {
        if (seen.has(failure)) return;
        if (seen.size < 64) seen.add(failure);
        if (!clearing) {
          clearing = true;
          queueMicrotask(() => {
            seen.clear();
            clearing = false;
          });
        }
      }
      const type = errorType(failure);
      producerFor(scope).emit(
        "runtime.failed",
        boundary === "vue" || boundary === "view" ? "ui" : "app",
        {
          boundary,
          error_code: "unknown",
          ...(type ? { error_type: type } : {}),
          ...script,
        },
        context,
        script?.error_code === "resize_observer_deferred" ? "warn" : "error",
      );
    } catch {
      // Error reporting must not recursively report its own failure.
    } finally {
      reporting = false;
    }
  };
}

const diagnosticFailure = createFailureReporter();
export const reportFailure: ReturnType<typeof createFailureReporter> = (
  boundary,
  failure,
  scope,
  context,
  script,
) => {
  diagnosticFailure(boundary, failure, scope, context, script);
  if (script?.error_code !== "resize_observer_deferred")
    captureIncident(boundary, failure, scope, boundary !== "resource");
};

interface HandlerOptions {
  target?: Window;
  report?: typeof reportFailure;
  entryUrl?: string;
}
const installed = new WeakMap<App, () => void>();

export function installWindowFailureHandlers({
  target = window,
  report = reportFailure,
  entryUrl,
}: HandlerOptions = {}): () => void {
  const onError = (event: Event) => {
    if (event instanceof ErrorEvent)
      report(
        "script",
        event.error,
        undefined,
        undefined,
        scriptEvidence(event, entryUrl),
      );
    else report("resource", event);
  };
  const onRejection = (event: PromiseRejectionEvent) => {
    report("promise", event.reason);
  };
  target.addEventListener("error", onError, true);
  target.addEventListener("unhandledrejection", onRejection);
  return () => {
    target.removeEventListener("error", onError, true);
    target.removeEventListener("unhandledrejection", onRejection);
  };
}

export function installFailureHandlers(
  app: App,
  options?: HandlerOptions,
): () => void {
  const existing = installed.get(app);
  if (existing) return existing;
  const report = options?.report ?? reportFailure;
  const previous = app.config.errorHandler;
  const vueHandler: NonNullable<App["config"]["errorHandler"]> = (
    error,
    instance,
    info,
  ) => {
    report("vue", error);
    previous?.(error, instance, info);
  };
  app.config.errorHandler = vueHandler;
  const removeWindowHandlers = installWindowFailureHandlers(options);
  let active = true;
  const cleanup = () => {
    if (!active) return;
    active = false;
    if (app.config.errorHandler === vueHandler)
      app.config.errorHandler = previous;
    removeWindowHandlers();
    installed.delete(app);
  };
  installed.set(app, cleanup);
  return cleanup;
}
