import { afterEach, expect, test, vi } from "vitest";
import { effectScope } from "vue";
import { useSyncClose } from "./useSyncClose";

const working = {
  state: "working",
  progress: { uploaded: 12, total: 12 },
} as const;
const interrupted = {
  state: "attention",
  progress: working.progress,
  capacity: false,
} as const;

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
