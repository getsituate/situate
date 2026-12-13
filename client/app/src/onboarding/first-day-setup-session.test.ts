import { afterEach, expect, it, vi } from "vitest";
import { firstDaySetupSession } from "./first-day-setup-session";
import type { FirstDaySnapshot } from "./first-day";

const native = vi.hoisted(() => ({
  loadFirstDay: vi.fn(),
  updateFirstDay: vi.fn(),
}));
vi.mock("./first-day", () => native);

function snapshot(context = "", revision = "one"): FirstDaySnapshot {
  return {
    revision,
    record: { stage: "about", context, showSuggestions: true, started: {} },
  };
}
afterEach(() => {
  vi.resetAllMocks();
  vi.useRealTimers();
});

it("serializes context writes and saves the latest edit before leaving setup", async () => {
  vi.useFakeTimers();
  native.loadFirstDay.mockResolvedValue(snapshot());
  const session = firstDaySetupSession("studio", vi.fn());
  await session.load();
  let acknowledge!: (value: FirstDaySnapshot) => void;
  native.updateFirstDay.mockImplementationOnce(
    () =>
      new Promise<FirstDaySnapshot>((resolve) => {
        acknowledge = resolve;
      }),
  );
  native.updateFirstDay.mockResolvedValueOnce(snapshot("Latest idea", "three"));

  session.patch("First idea");
  await vi.advanceTimersByTimeAsync(200);
  session.patch("Latest idea");
  const leaving = session.flush();
  expect(native.updateFirstDay).toHaveBeenCalledExactlyOnceWith(
    "studio",
    "one",
    { type: "context", context: "First idea" },
  );
  acknowledge(snapshot("First idea", "two"));
  await leaving;
  expect(native.updateFirstDay).toHaveBeenLastCalledWith("studio", "two", {
    type: "context",
    context: "Latest idea",
  });
  expect(session.context.value).toBe("Latest idea");
  expect(session.snapshot.value?.record?.context).toBe("Latest idea");
  session.dispose();
});

it("does not replace another device’s description when a context write conflicts", async () => {
  vi.useFakeTimers();
  native.loadFirstDay.mockResolvedValueOnce(snapshot("Original", "one"));
  native.loadFirstDay.mockResolvedValue(snapshot("Edited elsewhere", "two"));
  native.updateFirstDay.mockRejectedValue(
    new Error("native.onboarding.storage.conflict"),
  );
  const session = firstDaySetupSession("studio", vi.fn());
  await session.load();
  session.patch("My unsaved edit");
  await expect(session.flush()).rejects.toThrow(
    "native.onboarding.storage.conflict",
  );
  expect(session.context.value).toBe("My unsaved edit");
  await expect(session.flush()).rejects.toThrow(
    "native.onboarding.storage.conflict",
  );
  expect(native.updateFirstDay).not.toHaveBeenCalledWith(
    "studio",
    "two",
    expect.anything(),
  );
  session.dispose();
});
