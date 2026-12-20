import { afterEach, expect, test, vi } from "vitest";
import { effectScope } from "vue";
import { useSyncClose } from "./useSyncClose";
import type { ExchangeStatus } from "./exchange-status";

const working = {
  state: "working",
  progress: { uploaded: 12, total: 12 },
} as const;
const interrupted = {
  state: "attention",
  progress: working.progress,
  capacity: false,
} as const;

const exchange: ExchangeStatus = {
  bindingId: "bound-copy",
  phase: "pending",
  knownPending: true,
  checkId: null,
  lastIntegratedAt: null,
};

afterEach(() => vi.useRealTimers());

function start() {
  vi.useFakeTimers();
  const scope = effectScope();
  const close = vi.fn();
  const attempt = scope.run(() => useSyncClose(close))!;
  return { scope, close, attempt };
}

test("only publication for the selected workspace closes it within the grace period", () => {
  const { scope, close, attempt } = start();
  try {
    attempt.request("garden", working);
    attempt.published("other");
    expect(close).not.toHaveBeenCalled();
    expect(attempt.pending.value?.phase).toBe("checking");
    attempt.published("garden");
    vi.advanceTimersByTime(3100);
    expect(close).toHaveBeenCalledExactlyOnceWith("garden", false);
    expect(attempt.pending.value).toBeUndefined();
  } finally {
    scope.stop();
  }
});

test("confirmed publication closes the workspace even after the close prompt appears", () => {
  const { scope, close, attempt } = start();
  try {
    attempt.request("garden", working);
    vi.advanceTimersByTime(3100);
    expect(attempt.pending.value?.phase).toBe("choice");

    attempt.published("garden");
    attempt.published("garden");
    expect(close).toHaveBeenCalledExactlyOnceWith("garden", false);
    expect(attempt.pending.value).toBeUndefined();
  } finally {
    scope.stop();
  }
});

test("a terminal check received before its acknowledgement closes only the bound workspace", async () => {
  const { scope, close, attempt } = start();
  try {
    let acknowledge!: (value: ExchangeStatus) => void;
    attempt.requestExchange(
      "garden",
      exchange,
      () =>
        new Promise((resolve) => {
          acknowledge = resolve;
        }),
    );
    const quiet = {
      ...exchange,
      phase: "quiet",
      checkId: 7,
      knownPending: false,
    } as const;
    attempt.exchangeChanged("garden", { ...quiet, bindingId: "other-copy" });
    attempt.exchangeChanged("other", quiet);
    expect(close).not.toHaveBeenCalled();
    attempt.exchangeChanged("garden", quiet);
    expect(close).not.toHaveBeenCalled();
    acknowledge({ ...exchange, phase: "checking", checkId: 7 });
    await Promise.resolve();
    expect(close).not.toHaveBeenCalled();
    attempt.exchangeChanged("garden", { ...quiet, lastIntegratedAt: 1234 });
    expect(close).toHaveBeenCalledExactlyOnceWith("garden", false);
  } finally {
    scope.stop();
  }
});

test("keep open ignores a native check that finishes later", async () => {
  const { scope, close, attempt } = start();
  try {
    let acknowledge!: (value: ExchangeStatus) => void;
    attempt.requestExchange(
      "garden",
      exchange,
      () =>
        new Promise((resolve) => {
          acknowledge = resolve;
        }),
    );
    vi.advanceTimersByTime(3100);
    expect(attempt.pending.value?.phase).toBe("choice");
    attempt.choose("keep");
    acknowledge({
      ...exchange,
      phase: "quiet",
      checkId: 8,
      knownPending: false,
      lastIntegratedAt: 1234,
    });
    await Promise.resolve();
    expect(close).not.toHaveBeenCalled();
    expect(attempt.pending.value).toBeUndefined();
  } finally {
    scope.stop();
  }
});

test("keep open clears the decision even when a pending transfer later publishes", () => {
  const { scope, close, attempt } = start();
  try {
    attempt.request("garden", working);
    vi.advanceTimersByTime(3000);
    attempt.choose("wait");
    attempt.update("garden", interrupted);
    expect(attempt.pending.value).toMatchObject({
      phase: "waiting",
      transfer: interrupted,
    });
    expect(close).not.toHaveBeenCalled();
    attempt.choose("keep");
    attempt.published("garden");
    expect(close).not.toHaveBeenCalled();
    expect(attempt.pending.value).toBeUndefined();
  } finally {
    scope.stop();
  }
});
